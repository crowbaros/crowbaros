mod projects;

use crate::common;

use common::fake_harness::FakeHarnessHandle;
use common::{LIMIT, TempDir};
use crowbar_lever::keyring::{Keyring, MemoryKeyring};
use crowbar_lever::log::Log;
use crowbar_lever::probe::{InstanceProber, ProbeResult};
use crowbar_lever::service::{Broadcast, Service, unix_now};
use crowbar_lever::settings::{
    ANTIGRAVITY_INSTANCE_ID, LeverSettings, SETTINGS_VERSION, SettingsManager, write_settings_file,
};
use crowbar_lever::store::Store;
use crowbar_protocol::lever::{HarnessInstanceConfig, InstanceState};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SENTINEL: &str = "sk-provider-secret-never-leak-5512093";

struct ReadyProber;

impl InstanceProber for ReadyProber {
    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        ProbeResult {
            confirmed_by: None,
            account: None,
            installed: true,
            state: if instance.enabled {
                InstanceState::Ready
            } else {
                InstanceState::Off
            },
            version: Some("1.6.1".into()),
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
            keyring_probed: true,
        }
    }
}

struct Rig {
    svc: Service,
    log: Log,
    keyring: Arc<MemoryKeyring>,
    settings: PathBuf,
    db: PathBuf,
    log_path: PathBuf,
    _dir: TempDir,
}

impl Rig {
    fn new(initial: Option<LeverSettings>, keyring: Arc<MemoryKeyring>) -> Self {
        Self::open(TempDir::new(), initial, keyring)
    }

    fn open(dir: TempDir, initial: Option<LeverSettings>, keyring: Arc<MemoryKeyring>) -> Self {
        let settings = dir.0.join("lever.json");
        if let Some(cfg) = initial {
            write_settings_file(&settings, &cfg).unwrap();
        }
        let db = dir.0.join("lever.sqlite");
        let log_path = dir.0.join("lever.log");
        let store = Store::open(&db, unix_now()).unwrap();
        let log = Log::open(log_path.clone()).unwrap();
        let kr: Arc<dyn Keyring> = keyring.clone();
        let svc = Service::with_settings(
            store,
            SettingsManager::from_file(settings.clone()),
            Box::new(FakeHarnessHandle::new(Default::default()).factory()),
            Box::new(ReadyProber),
            kr,
            None,
            dir.0.join("tools.sock"),
            Duration::from_secs(30),
            Duration::from_secs(5),
            Duration::from_millis(50),
            Duration::from_millis(50),
        );
        let mut rig = Self {
            svc,
            log,
            keyring,
            settings,
            db,
            log_path,
            _dir: dir,
        };
        rig.settle();
        rig
    }

    fn settle(&mut self) {
        self.ask(json!({"op":"instances"}));
    }

    fn ask_as(&mut self, is_person: bool, request: Value) -> (Value, Vec<Broadcast>) {
        let out = self.svc.handle_request(1, is_person, false, &request, &mut self.log);
        match out.reply {
            Some(reply) => (reply, out.broadcasts),
            None => self.finish(out.broadcasts),
        }
    }

    fn finish(&mut self, mut broadcasts: Vec<Broadcast>) -> (Value, Vec<Broadcast>) {
        let deadline = Instant::now() + LIMIT;
        while Instant::now() < deadline {
            for effects in [self.svc.on_probe_ready(&mut self.log), self.svc.on_wake(&mut self.log)] {
                broadcasts.extend(effects.broadcasts);
                if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == 1) {
                    return (reply.message, broadcasts);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no reply after the worker wake")
    }

    fn keyring_changed(&mut self) -> Vec<Broadcast> {
        let mut broadcasts = self.svc.on_keyring_changed(&mut self.log).broadcasts;
        broadcasts.extend(self.ask(json!({"op":"capability-status"})).1);
        broadcasts
    }

    fn ask(&mut self, request: Value) -> (Value, Vec<Broadcast>) {
        self.ask_as(true, request)
    }

    fn status(&mut self) -> Value {
        let (reply, _) = self.ask(json!({"op": "capability-status"}));
        assert_eq!(reply["reply"], "capability-status", "{reply}");
        reply["image_generation"].clone()
    }

    fn file(&self) -> Value {
        serde_json::from_slice(&std::fs::read(&self.settings).unwrap()).unwrap()
    }

    fn assert_no_leak(&self, frames: &[&Value]) {
        for frame in frames {
            assert!(!frame.to_string().contains(SENTINEL), "{frame}");
        }
        for path in [&self.settings, &self.db, &self.log_path] {
            if let Ok(bytes) = std::fs::read(path) {
                assert!(
                    !bytes.windows(SENTINEL.len()).any(|w| w == SENTINEL.as_bytes()),
                    "{} holds the secret",
                    path.display()
                );
            }
        }
    }
}

fn capability_event(broadcasts: &[Broadcast]) -> Option<&Value> {
    broadcasts
        .iter()
        .map(|b| &b.message)
        .find(|m| m["event"] == "capability-status")
}

fn openai(id: &str, name: &str) -> Value {
    json!({"id": id, "kind": "openai-images", "name": name})
}

fn local(id: &str, name: &str) -> Value {
    json!({"id": id, "kind": "openai-images", "name": name, "base_url": "http://127.0.0.1:8080"})
}

#[test]
fn providers_round_trip_through_the_person_socket_with_their_key_kept_in_the_keyring() {
    let keyring = MemoryKeyring::unlocked();
    let mut rig = Rig::new(None, Arc::clone(&keyring));

    let status = rig.status();
    assert_eq!(status["state"], "unavailable");
    assert_eq!(status["reason_code"], "no-backend");
    assert!(status.get("providers").is_none());

    let (reply, broadcasts) =
        rig.ask(json!({"op": "add-provider", "provider": openai("openai", "OpenAI"), "api_key": SENTINEL}));
    assert_eq!(reply["reply"], "capability-status", "{reply}");
    let event = capability_event(&broadcasts).expect("watchers hear of the new Provider");
    assert_eq!(event["image_generation"], reply["image_generation"]);
    let provider = &reply["image_generation"]["providers"][0];
    assert_eq!(provider["id"], "openai");
    assert_eq!(provider["key_status"], "set");
    assert_eq!(provider["api_key_secret"], "API_KEY");
    assert_eq!(provider["base_url"], "https://api.openai.com");
    assert_eq!(provider["default_model"], "gpt-image-1");
    assert_eq!(reply["image_generation"]["state"], "ready");
    assert_eq!(
        reply["image_generation"]["resolved"],
        json!({"kind": "provider", "provider": "openai", "provider_name": "OpenAI", "model": "gpt-image-1"})
    );
    assert_eq!(keyring.provider_keys_for("openai"), vec!["API_KEY".to_string()]);
    assert!(keyring.holds_value(SENTINEL));
    assert_eq!(rig.file()["version"], SETTINGS_VERSION);
    assert_eq!(rig.file()["providers"][0]["api_key_secret"], "API_KEY");
    rig.assert_no_leak(&[&reply, event]);

    let (reply, _) = rig.ask(json!({"op": "add-provider", "provider": openai("openai", "Again")}));
    assert_eq!(reply["code"], "already-exists", "{reply}");
    let (reply, _) = rig.ask(json!({"op": "add-provider", "provider": openai("second", "openai")}));
    assert_eq!(reply["code"], "invalid-request", "{reply}");
    let (reply, _) = rig.ask(json!({"op": "add-provider", "provider": openai("bad id", "Bad")}));
    assert_eq!(reply["code"], "invalid-request", "{reply}");
    let (reply, _) = rig.ask(
        json!({"op": "add-provider", "provider": {"id": "lan", "kind": "openai-images", "name": "LAN", "base_url": "http://192.0.2.9:8000"}}),
    );
    assert_eq!(reply["code"], "invalid-request", "{reply}");
    let (reply, _) = rig.ask(json!({"op": "add-provider", "provider": openai("ctl", "Bad"), "api_key": "a\u{7}b"}));
    assert_eq!(reply["code"], "invalid-request", "{reply}");
    for key in [" leading", "trailing ", "  "] {
        let (reply, _) = rig.ask(json!({"op":"add-provider","provider":openai("ctl","Bad"),"api_key":key}));
        assert_eq!(reply["code"], "invalid-request", "{reply}");
    }
    assert!(keyring.provider_keys_for("ctl").is_empty());

    let (reply, _) =
        rig.ask(json!({"op": "add-provider", "provider": {"id": "gemini", "kind": "google-gemini", "name": "Gemini"}}));
    let gemini = &reply["image_generation"]["providers"][1];
    assert_eq!(gemini["api_key_secret"], "API_KEY");
    assert_eq!(gemini["key_status"], "not-set");
    rig.ask(json!({"op": "remove-provider", "id": "gemini"}));

    let (reply, _) = rig.ask(json!({"op": "add-provider", "provider": local("local", "Local")}));
    let ig = &reply["image_generation"];
    assert_eq!(ig["providers"][1]["key_status"], "not-required");
    assert_eq!(ig["state"], "ambiguous");
    assert_eq!(ig["reason_code"], "ambiguous");
    assert!(ig["reason"].as_str().unwrap().contains("Choose one"), "{ig}");
    assert!(ig.get("resolved").is_none());

    let (reply, broadcasts) = rig.ask(json!({"op": "remove-provider-secret", "provider": "openai"}));
    assert_eq!(reply["image_generation"]["providers"][0]["key_status"], "not-set");
    assert_eq!(reply["image_generation"]["state"], "ready");
    assert_eq!(reply["image_generation"]["resolved"]["provider"], "local");
    assert!(capability_event(&broadcasts).is_some());
    assert!(keyring.provider_keys_for("openai").is_empty());

    let (reply, _) = rig.ask(json!({"op": "set-provider-secret", "provider": "openai", "value": SENTINEL}));
    assert_eq!(reply["image_generation"]["providers"][0]["key_status"], "set");
    assert_eq!(reply["image_generation"]["state"], "ambiguous");

    let (reply, _) = rig.ask(json!({
        "op": "update-provider",
        "provider": {"id": "local", "kind": "openai-images", "name": "Local", "base_url": "http://localhost:9000/v1",
                     "models": ["sdxl", "flux"], "enabled": false}
    }));
    let local_status = &reply["image_generation"]["providers"][1];
    assert_eq!(local_status["enabled"], false);
    assert_eq!(local_status["default_model"], "sdxl");
    assert_eq!(reply["image_generation"]["resolved"]["provider"], "openai");

    let (reply, _) = rig.ask(json!({"op": "remove-provider", "id": "openai"}));
    assert_eq!(reply["reply"], "capability-status", "{reply}");
    assert!(keyring.provider_keys_for("openai").is_empty());
    assert!(!keyring.holds_value(SENTINEL));
    assert!(
        rig.file()["providers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"] != "openai")
    );
    let (reply, _) = rig.ask(json!({"op": "remove-provider", "id": "openai"}));
    assert_eq!(reply["code"], "no-instance", "{reply}");
    rig.assert_no_leak(&[&reply]);
    let log = std::fs::read_to_string(&rig.log_path).unwrap();
    assert!(log.contains("added Provider 'openai'") && log.contains("removed Provider 'openai'"));
}

#[test]
fn a_locked_keyring_refuses_provider_keys_and_removal_and_leaves_settings_as_they_were() {
    let keyring = MemoryKeyring::unlocked();
    let mut rig = Rig::new(None, Arc::clone(&keyring));
    rig.ask(json!({"op": "add-provider", "provider": openai("openai", "OpenAI"), "api_key": "first-key"}));
    let saved = rig.file();
    keyring.set_locked(true);
    let updates = rig.keyring_changed();
    let event = capability_event(&updates).expect("watchers hear the keyring locked");
    assert_eq!(event["image_generation"]["providers"][0]["key_status"], "locked");
    assert_eq!(event["image_generation"]["reason_code"], "no-backend");

    let (reply, _) = rig.ask(json!({"op": "add-provider", "provider": openai("other", "Other"), "api_key": SENTINEL}));
    assert_eq!(reply["code"], "locked", "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("Unlock the desktop"));
    let (reply, _) = rig.ask(json!({"op": "set-provider-secret", "provider": "openai", "value": SENTINEL}));
    assert_eq!(reply["code"], "locked", "{reply}");
    let (reply, _) = rig.ask(json!({"op": "remove-provider-secret", "provider": "openai"}));
    assert_eq!(reply["code"], "locked", "{reply}");
    let (reply, _) = rig.ask(json!({"op": "remove-provider", "id": "openai"}));
    assert_eq!(reply["code"], "locked", "{reply}");
    let (reply, _) = rig.ask(json!({
        "op": "update-provider",
        "provider": {"id": "openai", "kind": "openai-images", "name": "OpenAI", "api_key_secret": "RENAMED"}
    }));
    assert_eq!(reply["code"], "locked", "{reply}");
    assert_eq!(rig.file(), saved);
    assert!(!keyring.holds_value(SENTINEL));

    rig.ask(json!({"op": "set-capabilities", "capabilities": {"image_generation": {"mode": "provider", "provider": "openai"}}}));
    let status = rig.status();
    assert_eq!(status["state"], "unavailable");
    assert_eq!(status["reason_code"], "keyring-locked");
    assert!(
        status["reason"].as_str().unwrap().contains("keyring is locked"),
        "{status}"
    );

    keyring.set_locked(false);
    let updates = rig.keyring_changed();
    let event = capability_event(&updates).expect("watchers hear the keyring unlocked");
    assert_eq!(event["image_generation"]["state"], "ready");
    assert!(
        rig.keyring_changed()
            .iter()
            .all(|b| b.message["event"] != "capability-status")
    );
    rig.assert_no_leak(&[&status, event]);
}

#[test]
fn explicit_pins_off_and_automatic_resolve_without_substituting_another_backend() {
    let mut settings = LeverSettings::default();
    settings.instance_mut(ANTIGRAVITY_INSTANCE_ID).unwrap().enabled = true;
    let mut rig = Rig::new(Some(settings), MemoryKeyring::unlocked());

    let status = rig.status();
    assert_eq!(status["state"], "ready", "{status}");
    assert_eq!(status["resolved"]["kind"], "harness");
    assert_eq!(status["resolved"]["instance"], ANTIGRAVITY_INSTANCE_ID);
    assert_eq!(status["harnesses"][0]["ready"], true);
    assert_eq!(status["harnesses"].as_array().unwrap().len(), 1);

    rig.ask(json!({"op": "add-provider", "provider": openai("openai", "OpenAI")}));
    let status = rig.status();
    assert_eq!(status["providers"][0]["key_status"], "not-set");
    assert_eq!(status["resolved"]["instance"], ANTIGRAVITY_INSTANCE_ID);

    rig.ask(json!({"op": "add-provider", "provider": local("local", "Local")}));
    assert_eq!(rig.status()["state"], "ambiguous");

    let (reply, broadcasts) = rig.ask(json!({
        "op": "set-capabilities",
        "capabilities": {"image_generation": {"mode": "provider", "provider": "local", "model": " flux "}}
    }));
    assert_eq!(reply["image_generation"]["resolved"]["provider"], "local");
    assert_eq!(reply["image_generation"]["resolved"]["model"], "flux");
    assert!(capability_event(&broadcasts).is_some());
    assert_eq!(rig.file()["capabilities"]["image_generation"]["model"], "flux");

    let (reply, _) = rig.ask(json!({
        "op": "set-capabilities",
        "capabilities": {"image_generation": {"mode": "provider", "provider": "openai"}}
    }));
    let ig = &reply["image_generation"];
    assert_eq!(ig["state"], "unavailable");
    assert_eq!(ig["reason_code"], "key-not-set");
    assert!(
        ig.get("resolved").is_none(),
        "a pinned Provider without its key is not replaced: {ig}"
    );

    let (reply, _) = rig.ask(json!({
        "op": "set-capabilities",
        "capabilities": {"image_generation": {"mode": "harness", "instance": "opencode"}}
    }));
    assert_eq!(reply["image_generation"]["reason_code"], "not-capable");
    assert!(reply["image_generation"].get("resolved").is_none());

    let (reply, _) = rig.ask(json!({
        "op": "set-capabilities",
        "capabilities": {"image_generation": {"mode": "harness", "instance": "no-such"}}
    }));
    assert_eq!(reply["code"], "invalid-request", "{reply}");
    let (reply, _) = rig.ask(json!({
        "op": "set-capabilities",
        "capabilities": {"image_generation": {"mode": "provider", "provider": "no-such"}}
    }));
    assert_eq!(reply["code"], "invalid-request", "{reply}");

    let (reply, _) = rig.ask(json!({"op": "set-capabilities", "capabilities": {"image_generation": {"mode": "off"}}}));
    assert_eq!(reply["image_generation"]["state"], "off");
    assert_eq!(reply["image_generation"]["reason_code"], "off");
    assert!(
        reply["image_generation"]["reason"]
            .as_str()
            .unwrap()
            .contains("Lever Settings")
    );

    rig.ask(json!({"op": "set-capabilities", "capabilities": {"image_generation": {"mode": "provider", "provider": "local"}}}));
    let (reply, _) = rig.ask(json!({"op": "remove-provider", "id": "local"}));
    assert_eq!(reply["image_generation"]["configured"], json!({"mode": "off"}));
    assert_eq!(reply["image_generation"]["state"], "off");
    assert!(
        reply["image_generation"].get("resolved").is_none(),
        "no other backend takes the removed Provider's place"
    );
    assert_eq!(rig.file()["capabilities"]["image_generation"], json!({"mode": "off"}));
    rig.ask(json!({"op": "set-capabilities", "capabilities": {}}));
    assert!(rig.file().get("capabilities").is_none());

    let mut instance = rig
        .svc
        .settings_snapshot()
        .instance(ANTIGRAVITY_INSTANCE_ID)
        .unwrap()
        .clone();
    instance.enabled = false;
    rig.ask(json!({"op": "update-instance", "instance": instance}));
    rig.settle();
    let status = rig.status();
    assert!(status.get("harnesses").is_none(), "{status}");
    assert_eq!(status["reason_code"], "no-backend");
}

#[test]
fn removing_a_pinned_harness_instance_turns_the_slot_off_rather_than_choosing_another() {
    let mut settings = LeverSettings::default();
    settings.instance_mut(ANTIGRAVITY_INSTANCE_ID).unwrap().enabled = true;
    let mut rig = Rig::new(Some(settings), MemoryKeyring::unlocked());
    let added = json!({
        "id": "agy-work", "kind": "antigravity", "name": "Antigravity Work", "accent": "", "enabled": true, "program": "agy"
    });
    let (reply, _) = rig.ask(json!({"op": "add-instance", "instance": added}));
    assert_eq!(reply["reply"], "instance", "{reply}");
    rig.settle();
    assert!(
        rig.svc
            .settings_snapshot()
            .instance("agy-work")
            .unwrap()
            .config_dir
            .is_some()
    );
    assert_eq!(rig.status()["resolved"]["instance"], ANTIGRAVITY_INSTANCE_ID);
    let pin = json!({"mode": "harness", "instance": "agy-work"});
    rig.ask(json!({"op": "set-capabilities", "capabilities": {"image_generation": pin}}));
    let status = rig.status();
    assert_eq!(status["configured"], pin);
    assert_eq!(status["state"], "unavailable");
    assert_eq!(status["reason_code"], "not-runnable");
    assert!(status.get("resolved").is_none());
    let (reply, broadcasts) = rig.ask(json!({"op": "remove-instance", "id": "agy-work"}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    let event = capability_event(&broadcasts).expect("watchers hear the slot turned off");
    assert_eq!(event["image_generation"]["configured"], json!({"mode": "off"}));
    assert_eq!(event["image_generation"]["state"], "off");
    assert_eq!(rig.file()["capabilities"]["image_generation"], json!({"mode": "off"}));
}

#[test]
fn the_shell_can_neither_read_nor_change_providers_and_never_hears_their_status() {
    let mut rig = Rig::new(None, MemoryKeyring::unlocked());
    for op in [
        json!({"op": "capability-status"}),
        json!({"op": "add-provider", "provider": openai("openai", "OpenAI"), "api_key": SENTINEL}),
        json!({"op": "set-provider-secret", "provider": "openai", "value": SENTINEL}),
        json!({"op": "remove-provider-secret", "provider": "openai"}),
        json!({"op": "remove-provider", "id": "openai"}),
        json!({"op": "update-provider", "provider": openai("openai", "OpenAI")}),
        json!({"op": "set-capabilities", "capabilities": {}}),
    ] {
        let (reply, _) = rig.ask_as(false, op.clone());
        assert_eq!(reply["code"], "unsupported", "{op}: {reply}");
    }
    assert!(!rig.keyring.holds_value(SENTINEL));
    assert!(!rig.settings.exists() || rig.file().get("providers").is_none());
}

#[test]
fn a_hand_edited_file_with_providers_reloads_live_and_a_bad_one_keeps_the_last_good_settings() {
    let keyring = MemoryKeyring::unlocked();
    let mut rig = Rig::new(None, Arc::clone(&keyring));
    rig.ask(json!({"op": "add-provider", "provider": openai("openai", "OpenAI"), "api_key": SENTINEL}));
    rig.status();

    let mut edited = rig.svc.settings_snapshot().clone();
    edited.providers[0].name = "OpenAI Images".into();
    write_settings_file(&rig.settings, &edited).unwrap();
    let mut updates = rig.svc.on_settings_changed(&mut rig.log).broadcasts;
    updates.extend(rig.ask(json!({"op":"capability-status"})).1);
    let event = capability_event(&updates).expect("watchers hear the edit");
    assert_eq!(event["image_generation"]["providers"][0]["name"], "OpenAI Images");

    let good = rig.svc.settings_snapshot().clone();
    let mut raw = rig.file();
    raw["providers"][0]["base_url"] = "https://key@api.openai.com".into();
    std::fs::write(&rig.settings, serde_json::to_vec(&raw).unwrap()).unwrap();
    let effects = rig.svc.on_settings_changed(&mut rig.log);
    let event = capability_event(&effects.broadcasts).expect("watchers hear the settings error");
    assert!(event["settings_error"].as_str().is_some());
    assert_eq!(rig.svc.settings_snapshot(), &good);
    assert_eq!(rig.status()["providers"][0]["name"], "OpenAI Images");
    let (reply, _) = rig.ask(json!({"op": "remove-provider", "id": "openai"}));
    assert_eq!(reply["code"], "settings-error", "{reply}");
    assert!(keyring.holds_value(SENTINEL));

    write_settings_file(&rig.settings, &LeverSettings::default()).unwrap();
    rig.svc.on_settings_changed(&mut rig.log);
    rig.status();
    assert!(
        keyring.provider_keys_for("openai").is_empty(),
        "a Provider removed by hand loses its key"
    );
    rig.assert_no_leak(&[]);
}

#[test]
fn a_query_that_observes_a_keyring_change_does_not_silence_the_watch() {
    let keyring = MemoryKeyring::unlocked();
    let mut rig = Rig::new(None, Arc::clone(&keyring));
    rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":SENTINEL}));
    keyring.set_locked(true);
    let (reply, broadcasts) = rig.ask(json!({"op":"capability-status"}));
    assert_eq!(reply["image_generation"]["providers"][0]["key_status"], "locked");
    let effects = rig.svc.on_keyring_changed(&mut rig.log);
    let event = capability_event(&broadcasts)
        .or_else(|| capability_event(&effects.broadcasts))
        .unwrap();
    assert_eq!(event["image_generation"], reply["image_generation"]);
    rig.assert_no_leak(&[event, &reply]);
}

#[test]
fn a_provider_removed_while_locked_loses_its_key_on_unlock() {
    let keyring = MemoryKeyring::unlocked();
    let mut rig = Rig::new(None, Arc::clone(&keyring));
    rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":SENTINEL}));
    keyring.set_locked(true);
    write_settings_file(&rig.settings, &LeverSettings::default()).unwrap();
    rig.svc.on_settings_changed(&mut rig.log);
    let (stalled, _) = rig.ask(json!({"op":"capability-status"}));
    assert!(stalled["settings_error"].as_str().unwrap().contains("Unlock"));
    assert!(keyring.holds_value(SENTINEL));
    assert!(rig.svc.settings_snapshot().providers.is_empty());
    keyring.set_locked(false);
    rig.svc.on_keyring_changed(&mut rig.log);
    rig.status();
    assert!(!keyring.holds_value(SENTINEL));
    rig.assert_no_leak(&[]);
}

#[test]
fn an_edit_while_the_keyring_worker_runs_prevents_the_commit_and_cleans_up_the_new_key() {
    let mut rig = Rig::new(None, MemoryKeyring::unlocked());
    let out = rig.svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"add-provider","provider":openai("art","Art"),"api_key":SENTINEL}),
        &mut rig.log,
    );
    assert!(out.reply.is_none());
    let edit = serde_json::to_vec(&json!({"version":SETTINGS_VERSION,"instances":[]})).unwrap();
    std::fs::write(&rig.settings, &edit).unwrap();
    let (reply, _) = rig.finish(out.broadcasts);
    assert_eq!(reply["code"], "refused", "{reply}");
    rig.status();
    assert_eq!(std::fs::read(&rig.settings).unwrap(), edit);
    assert!(!rig.keyring.holds_value(SENTINEL));
    rig.assert_no_leak(&[&reply]);
}

#[test]
fn updates_preserve_a_local_servers_key_and_never_forward_it_to_a_different_endpoint() {
    let mut rig = Rig::new(None, MemoryKeyring::unlocked());
    rig.ask(json!({"op":"add-provider","provider":local("art","Art"),"api_key":SENTINEL}));
    let (reply, _) = rig.ask(json!({"op":"update-provider","provider":local("art","New name")}));
    assert_eq!(reply["image_generation"]["providers"][0]["key_status"], "set");
    assert!(rig.keyring.holds_value(SENTINEL));
    let mut other = local("art", "Other");
    other["base_url"] = "https://example.org".into();
    let (reply, _) = rig.ask(json!({"op":"update-provider","provider":other}));
    assert_eq!(reply["image_generation"]["providers"][0]["key_status"], "not-set");
    assert!(!rig.keyring.holds_value(SENTINEL));
    rig.assert_no_leak(&[&reply]);
}

#[test]
fn provider_key_reads_do_not_block_the_loop_and_disconnected_peers_receive_no_reply() {
    let mut rig = Rig::new(None, MemoryKeyring::unlocked());
    rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":SENTINEL}));
    let query = json!({"op":"capability-status"});
    let first = rig.svc.handle_request(2, true, false, &query, &mut rig.log);
    assert!(first.reply.is_none());
    let second = rig.svc.handle_request(1, true, false, &query, &mut rig.log);
    assert!(second.reply.is_none());
    rig.svc.on_peer_gone(2);
    let status = rig
        .svc
        .handle_request(3, true, false, &json!({"op":"status"}), &mut rig.log);
    assert!(status.reply.is_some());
    let deadline = Instant::now() + LIMIT;
    while Instant::now() < deadline {
        let effects = rig.svc.on_probe_ready(&mut rig.log);
        assert!(!effects.replies.iter().any(|r| r.peer_id == 2));
        if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == 1) {
            assert_eq!(reply.message["image_generation"]["providers"][0]["key_status"], "set");
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no keyring probe reply")
}

#[test]
fn changing_a_destination_between_runs_cannot_reuse_the_previous_servers_key() {
    let keyring = MemoryKeyring::unlocked();
    let mut rig = Rig::new(None, Arc::clone(&keyring));
    rig.ask(json!({"op":"add-provider","provider":local("art","Art"),"api_key":SENTINEL}));
    let settings = rig.svc.settings_snapshot().clone();
    drop(rig);
    let mut same = Rig::new(Some(settings.clone()), Arc::clone(&keyring));
    assert_eq!(same.status()["providers"][0]["key_status"], "set");
    drop(same);
    for change_kind in [false, true] {
        let mut edited = settings.clone();
        if change_kind {
            edited.providers[0].kind = crowbar_protocol::lever::ProviderKind::GoogleGemini;
        } else {
            edited.providers[0].base_url = Some("https://example.org".into());
        }
        let mut restarted = Rig::new(Some(edited), Arc::clone(&keyring));
        assert_eq!(restarted.status()["providers"][0]["key_status"], "not-set");
        restarted.assert_no_leak(&[]);
    }
}

#[test]
fn a_conflicting_file_edit_while_removing_a_provider_preserves_its_key() {
    let mut rig = Rig::new(None, MemoryKeyring::unlocked());
    rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":SENTINEL}));
    let out = rig.svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"remove-provider","id":"art"}),
        &mut rig.log,
    );
    assert!(out.reply.is_none());
    let mut edited = rig.svc.settings_snapshot().clone();
    edited.providers[0].name = "New name".into();
    write_settings_file(&rig.settings, &edited).unwrap();
    let (reply, _) = rig.finish(out.broadcasts);
    assert_eq!(reply["code"], "refused", "{reply}");
    assert_eq!(rig.file()["providers"][0]["name"], "New name");
    assert!(rig.keyring.holds_value(SENTINEL));
    rig.assert_no_leak(&[&reply]);
}

#[test]
fn a_failed_key_deletion_restores_the_provider_and_its_pinned_slot() {
    let mut rig = Rig::new(None, MemoryKeyring::unlocked());
    rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":SENTINEL}));
    rig.ask(json!({"op":"set-capabilities","capabilities":{"image_generation":{"mode":"provider","provider":"art"}}}));
    let before = rig.file();
    rig.keyring.fail_next(crowbar_lever::keyring::KeyringError::Failed(
        "Could not delete key.".into(),
    ));
    let (reply, _) = rig.ask(json!({"op":"remove-provider","id":"art"}));
    assert_eq!(reply["code"], "keyring-error", "{reply}");
    assert_eq!(rig.file(), before);
    assert_eq!(rig.status()["resolved"]["provider"], "art");
    assert!(rig.keyring.holds_value(SENTINEL));
    rig.assert_no_leak(&[&reply]);
}

#[test]
fn a_failed_key_deletion_retries_cleanup_if_a_new_file_edit_prevents_rollback() {
    let mut rig = Rig::new(None, MemoryKeyring::unlocked());
    rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":SENTINEL}));
    rig.keyring.fail_next(crowbar_lever::keyring::KeyringError::Failed(
        "Could not delete key.".into(),
    ));
    let out = rig.svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"remove-provider","id":"art"}),
        &mut rig.log,
    );
    assert!(out.reply.is_none());
    let deadline = Instant::now() + LIMIT;
    while Instant::now() < deadline {
        let effects = rig.svc.on_probe_ready(&mut rig.log);
        assert!(effects.replies.is_empty());
        if rig.svc.settings_snapshot().providers.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rig.svc.settings_snapshot().providers.is_empty());
    let mut edited = rig.svc.settings_snapshot().clone();
    edited.capabilities.image_generation = crowbar_protocol::lever::CapabilityTarget::Off;
    write_settings_file(&rig.settings, &edited).unwrap();
    let (reply, _) = rig.finish(out.broadcasts);
    assert_eq!(reply["code"], "refused", "{reply}");
    rig.svc.on_settings_changed(&mut rig.log);
    assert_eq!(rig.status()["state"], "off");
    assert!(!rig.keyring.holds_value(SENTINEL));
    rig.assert_no_leak(&[&reply]);
}

#[test]
fn replacing_a_named_key_can_finish_across_an_unrelated_settings_edit() {
    let mut rig = Rig::new(None, MemoryKeyring::unlocked());
    rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":"first-key"}));
    let out = rig.svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"set-provider-secret","provider":"art","value":SENTINEL}),
        &mut rig.log,
    );
    assert!(out.reply.is_none());
    let mut edited = rig.svc.settings_snapshot().clone();
    edited.capabilities.image_generation = crowbar_protocol::lever::CapabilityTarget::Off;
    write_settings_file(&rig.settings, &edited).unwrap();
    rig.svc.on_settings_changed(&mut rig.log);
    let (reply, _) = rig.finish(out.broadcasts);
    assert_eq!(reply["reply"], "capability-status", "{reply}");
    assert_eq!(reply["image_generation"]["state"], "off");
    assert!(rig.keyring.holds_value(SENTINEL));
    rig.assert_no_leak(&[&reply]);
}

#[test]
fn cleanup_after_a_locked_removal_survives_restart_and_does_not_delete_a_later_key() {
    let keyring = MemoryKeyring::unlocked();
    let mut rig = Rig::new(None, Arc::clone(&keyring));
    rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":SENTINEL}));
    keyring.set_locked(true);
    write_settings_file(&rig.settings, &LeverSettings::default()).unwrap();
    rig.svc.on_settings_changed(&mut rig.log);
    rig.status();
    assert!(keyring.holds_value(SENTINEL));
    let Rig { _dir: dir, svc, .. } = rig;
    drop(svc);
    let mut rig = Rig::open(dir, None, Arc::clone(&keyring));
    keyring.set_locked(false);
    rig.svc.on_keyring_changed(&mut rig.log);
    rig.status();
    assert!(!keyring.holds_value(SENTINEL));
    let (reply, _) = rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":"new-entry"}));
    assert_eq!(reply["image_generation"]["providers"][0]["key_status"], "set");
    let Rig { _dir: dir, svc, .. } = rig;
    drop(svc);
    let mut rig = Rig::open(dir, None, Arc::clone(&keyring));
    assert_eq!(rig.status()["providers"][0]["key_status"], "set");
    assert!(keyring.holds_value("new-entry"));
    rig.assert_no_leak(&[&reply]);
}

#[test]
fn a_failed_cleanup_record_is_reported_and_retried_while_the_keyring_is_locked() {
    let keyring = MemoryKeyring::unlocked();
    let mut rig = Rig::new(None, Arc::clone(&keyring));
    rig.ask(json!({"op":"add-provider","provider":openai("art","Art"),"api_key":SENTINEL}));
    keyring.set_locked(true);
    let db = rusqlite::Connection::open(&rig.db).unwrap();
    db.execute_batch(
        "CREATE TRIGGER deny_marker BEFORE INSERT ON meta
         WHEN NEW.key GLOB 'remove_provider_key:*' BEGIN SELECT RAISE(ABORT, 'busy'); END;",
    )
    .unwrap();
    write_settings_file(&rig.settings, &LeverSettings::default()).unwrap();
    rig.svc.on_settings_changed(&mut rig.log);
    let (error, _) = rig.ask(json!({"op":"capability-status"}));
    assert!(error["settings_error"].as_str().unwrap().contains("storage"), "{error}");
    db.execute_batch("DROP TRIGGER deny_marker").unwrap();
    let (pending, _) = rig.ask(json!({"op":"capability-status"}));
    assert!(
        pending["settings_error"].as_str().unwrap().contains("Unlock"),
        "{pending}"
    );
    drop(db);
    let Rig { _dir: dir, svc, .. } = rig;
    drop(svc);
    keyring.set_locked(false);
    let mut rig = Rig::open(dir, None, Arc::clone(&keyring));
    rig.status();
    assert!(!keyring.holds_value(SENTINEL));
    rig.assert_no_leak(&[&error, &pending]);
}

#[test]
fn stale_provider_forms_cannot_change_the_key_or_configuration_of_a_retargeted_id() {
    for action in [
        "set-provider-secret",
        "remove-provider-secret",
        "update-provider",
        "remove-provider",
    ] {
        let mut rig = Rig::new(None, MemoryKeyring::unlocked());
        rig.ask(json!({"op":"add-provider","provider":local("art","Art"),"api_key":"example-value"}));
        let expected = rig.file()["providers"][0].clone();
        let mut changed = expected.clone();
        changed["base_url"] = "https://example.org".into();
        rig.ask(json!({"op":"update-provider","provider":changed}));
        rig.ask(json!({"op":"set-provider-secret","provider":"art","value":"replacement-value"}));
        let saved = rig.file();
        let mut stale = json!({"op":action,"expected":expected});
        match action {
            "update-provider" => stale["provider"] = expected,
            "remove-provider" => stale["id"] = "art".into(),
            _ => stale["provider"] = "art".into(),
        }
        if action == "set-provider-secret" {
            stale["value"] = SENTINEL.into();
        }
        let (reply, _) = rig.ask(stale);
        assert_eq!(reply["code"], "refused", "{action} {reply}");
        assert_eq!(rig.file(), saved);
        assert!(rig.keyring.holds_value("replacement-value"));
        assert!(!rig.keyring.holds_value(SENTINEL));
        rig.assert_no_leak(&[&reply]);
    }
}
