use super::*;
use crowbar_lever::keyring::{Keyring, MemoryKeyring};
use crowbar_lever::probe::SystemInstanceProber;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

const ID: &str = "builtin-antigravity";
const SIGNED_IN: &str = "echo 'Signed in as person@example.org (Google OAuth).'";
const SIGNED_OUT: &str = "echo \"Error: not signed in; run 'agy login' to sign in\" >&2; exit 1";
const NO_KEYRING: &str = "echo 'W1223 09:00:00.000000 1 composite_token_storage.go:905] Failed to load stored token \
    from keyring, falling back to file: dial unix /nonexistent: connect: no such file or directory' >&2; \
    echo \"Error: not signed in; run 'agy login' to sign in\" >&2; exit 1";
const OLDER_CLI: &str = "echo 'Error: flags provided but not defined: -status' >&2; exit 2";
const KILLED: &str = "kill -9 $$";
const HANGS: &str = "exec sleep 60";

struct Rig {
    dir: TempDir,
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    keyring: Arc<MemoryKeyring>,
}

impl Rig {
    fn new(answer: &str, change: impl FnOnce(&mut HarnessInstanceConfig, &TempDir)) -> Self {
        let dir = TempDir::new();
        let program = dir.0.join("agy");
        std::fs::write(
            &program,
            "#!/bin/sh\ncase \"$*\" in\n--version) echo 1.5.30 ;;\n'login --status') echo asked >> \"$0.calls\"; . \"$0.answer\" ;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.0.join("agy.answer"), answer).unwrap();
        let mut instance: HarnessInstanceConfig = serde_json::from_value(json!({
            "id": ID, "kind": "antigravity", "name": "Antigravity", "program": program,
        }))
        .unwrap();
        change(&mut instance, &dir);
        let keyring = MemoryKeyring::unlocked();
        let (svc, handle, log) = with_prober(
            &dir,
            SettingsManager::in_memory(LeverSettings {
                instances: vec![instance],
                ..Default::default()
            }),
            Box::new(SystemInstanceProber::new(Arc::clone(&keyring) as Arc<dyn Keyring>)),
            Arc::clone(&keyring) as Arc<dyn Keyring>,
        );
        Self {
            dir,
            svc,
            handle,
            log,
            keyring,
        }
    }

    fn answer(&self, answer: &str) {
        std::fs::write(self.dir.0.join("agy.answer"), answer).unwrap();
    }

    fn times_asked(&self) -> usize {
        std::fs::read_to_string(self.dir.0.join("agy.calls"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    fn ask(&mut self, request: &Value) -> Value {
        if let Some(reply) = self.svc.handle_request(5, true, false, request, &mut self.log).reply {
            return reply;
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let replies = self.svc.on_probe_ready(&mut self.log).replies;
            if let Some(reply) = replies.into_iter().find(|reply| reply.peer_id == 5) {
                return reply.message;
            }
            assert!(Instant::now() < deadline, "no reply to {request}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn check(&mut self) -> Value {
        let snapshot = self.ask(&json!({"op": "check-instances"}));
        assert!(!snapshot.to_string().contains("person@example.org"), "{snapshot}");
        snapshot["instances"][0].clone()
    }

    fn settled(&mut self) -> Value {
        self.ask(&json!({"op": "instances"}))["instances"][0].clone()
    }

    fn load_models(&mut self) {
        let cwd = self.dir.0.to_str().unwrap().to_owned();
        self.check();
        let models = json!({"op": "models", "instance": ID, "cwd": cwd});
        assert!(
            self.svc
                .handle_request(6, true, false, &models, &mut self.log)
                .reply
                .is_none()
        );
        let model = "gemini-4-neon";
        self.handle.push_events([
            HarnessEvent::Initialized,
            HarnessEvent::ModelsProbed {
                cwd: cwd.clone(),
                result: Ok(ModelCatalog {
                    supported: true,
                    models: vec![ModelOption {
                        id: model.into(),
                        name: "Gemini 4 Neon".into(),
                        provider: None,
                    }],
                    default_model: Some(model.into()),
                    modes: vec!["ask-first".into()],
                    efforts: Default::default(),
                }),
            },
            HarnessEvent::EffortsProbed {
                target: EffortTarget::new(&cwd, model),
                result: Ok(vec![EffortOption {
                    id: "high".into(),
                    name: "High".into(),
                }]),
            },
        ]);
        self.svc.on_harness_readable(&mut self.log);
    }

    fn delegation(&mut self) -> Value {
        let cwd = self.dir.0.to_str().unwrap().to_owned();
        let targets = self.ask(&json!({
            "op": "review-targets", "cwd": cwd, "instance": ID,
            "parent_instance": ID, "parent_mode": "full-access",
        }));
        targets["targets"][0]["status"].clone()
    }

    fn starts_a_thread(&mut self) {
        let cwd = self.dir.0.to_str().unwrap().to_owned();
        let sent = self.ask(&json!({"op": "send", "instance": ID, "text": "Hello", "cwd": cwd, "mode": "ask-first"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
    }
}

#[test]
fn antigravity_shows_the_sign_in_the_cli_reports_at_each_check() {
    let mut rig = Rig::new(SIGNED_IN, |_, _| {});
    for (answer, state) in [
        (SIGNED_IN, "signed-in"),
        (SIGNED_OUT, "not-signed-in"),
        (SIGNED_IN, "signed-in"),
        (NO_KEYRING, "ready"),
    ] {
        rig.answer(answer);
        let shown = rig.check();
        assert_eq!(shown["state"], state, "{answer}: {shown}");
        assert_eq!(shown["version"], "1.5.30");
        assert!(shown.get("signed_in_as").is_none(), "{shown}");
    }
}

#[test]
fn a_sign_in_check_without_an_answer_leaves_antigravity_threads_and_delegation_working() {
    let mut rig = Rig::new(SIGNED_IN, |_, _| {});
    rig.load_models();
    assert_eq!(rig.delegation(), "available");
    rig.answer(SIGNED_OUT);
    rig.check();
    assert_eq!(rig.delegation(), "not-signed-in");
    for answer in [NO_KEYRING, OLDER_CLI, KILLED, HANGS] {
        rig.answer(answer);
        assert_eq!(rig.check()["state"], "ready", "{answer}");
        assert_eq!(rig.delegation(), "available", "{answer}");
        rig.starts_a_thread();
    }
}

#[test]
fn a_locked_keyring_keeps_lever_from_asking_antigravity_who_is_signed_in() {
    let mut rig = Rig::new(SIGNED_OUT, |_, _| {});
    assert_eq!(rig.check()["state"], "not-signed-in");
    let asked = rig.times_asked();
    rig.keyring.set_locked(true);
    assert_eq!(rig.check()["state"], "ready");
    assert_eq!(rig.times_asked(), asked);
}

fn own_folder(answer: &str) -> Rig {
    Rig::new(answer, |instance, dir| {
        let folder = |name: &str| dir.0.join(name).to_string_lossy().into_owned();
        instance.config_dir = Some(folder("own"));
        instance.env.insert("HOME".into(), folder("home"));
    })
}

#[test]
fn an_antigravity_folder_that_picks_its_own_credentials_is_not_judged_by_another() {
    for holder in ["own", "home/.gemini"] {
        for (file, text) in [
            ("antigravity-oauth-token", "{}"),
            ("settings.json", r#"{"modelProvider": "gemini"}"#),
            ("settings.json", r#"{"gateway": {}}"#),
        ] {
            let mut rig = own_folder(SIGNED_IN);
            let folder = rig.dir.0.join(holder).join("antigravity-cli");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("settings.json"), r#"{"trustedWorkspaces": ["/gateway"]}"#).unwrap();
            assert_eq!(rig.check()["state"], "signed-in", "{holder}");
            std::fs::write(folder.join(file), text).unwrap();
            assert_eq!(rig.check()["state"], "ready", "{holder}: {text}");
        }
    }
}

#[test]
fn an_antigravity_folder_the_cli_did_not_check_is_never_reported_signed_out() {
    let mut rig = own_folder(SIGNED_OUT);
    rig.load_models();
    assert_eq!(rig.check()["state"], "ready");
    assert_ne!(rig.delegation(), "not-signed-in");
    rig.starts_a_thread();
}

#[test]
fn antigravity_is_asked_who_is_signed_in_once_the_keyring_unlocks() {
    let mut rig = Rig::new(SIGNED_IN, |_, _| {});
    rig.check();
    let asked = rig.times_asked();
    rig.keyring.set_locked(true);
    let shown = rig.check();
    assert_eq!(shown["state"], "ready");
    assert!(
        shown.get("keyring_locked").is_none_or(|locked| locked == false),
        "{shown}"
    );
    rig.svc.on_keyring_changed(&mut rig.log);
    assert_eq!(rig.settled()["state"], "ready");
    assert_eq!(rig.times_asked(), asked);
    rig.keyring.set_locked(false);
    rig.svc.on_keyring_changed(&mut rig.log);
    assert_eq!(rig.settled()["state"], "signed-in");
    assert_eq!(rig.times_asked(), asked + 1);
    rig.svc.on_keyring_changed(&mut rig.log);
    rig.settled();
    assert_eq!(rig.times_asked(), asked + 1);
}

#[test]
fn a_harness_that_answers_is_shown_before_a_slower_one_does() {
    let mut rig = Rig::new(SIGNED_IN, |_, _| {});
    rig.check();
    rig.answer("while [ ! -e \"$0.go\" ]; do sleep 0.01; done");
    let quick = rig.dir.0.join("quick");
    std::fs::write(&quick, "#!/bin/sh\necho 1.2.3\n").unwrap();
    std::fs::set_permissions(&quick, std::fs::Permissions::from_mode(0o755)).unwrap();
    rig.ask(&json!({"op": "add-instance", "instance": {
        "id": "quick", "kind": "acp", "name": "Quick", "program": quick,
    }}));
    let deadline = Instant::now() + Duration::from_secs(20);
    let shows_quick = |event: &Value| {
        let instances = event["instances"].as_array().map_or(&[][..], Vec::as_slice);
        instances.iter().any(|instance| instance["version"] == "1.2.3")
    };
    while !rig
        .svc
        .on_probe_ready(&mut rig.log)
        .broadcasts
        .iter()
        .any(|event| shows_quick(&event.message))
    {
        assert!(Instant::now() < deadline, "the quick harness was never shown");
        std::thread::sleep(Duration::from_millis(2));
    }
    let list = json!({"op": "instances"});
    assert!(
        rig.svc
            .handle_request(5, true, false, &list, &mut rig.log)
            .reply
            .is_none()
    );
    std::fs::write(rig.dir.0.join("agy.go"), "").unwrap();
    assert_eq!(rig.settled()["state"], "signed-in");
}
