//! In-process integration tests for Lever's OS-skill symlink synchronizer
//! across startup and live harness-instance mutations.

use crate::common;

use common::fake_harness::FakeHarnessHandle;
use common::{LIMIT, TempDir};
use crowbar_lever::keyring::{Keyring, MemoryKeyring};
use crowbar_lever::log::Log;
use crowbar_lever::probe::{InstanceProber, KeyringProbe, ProbeResult};
use crowbar_lever::service::{Service, unix_now};
use crowbar_lever::settings::SettingsManager;
use crowbar_lever::skills::SkillsSync;
use crowbar_lever::store::Store;
use crowbar_protocol::lever::{HarnessInstanceConfig, InstanceState};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

struct StubProber;

impl InstanceProber for StubProber {
    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        ProbeResult {
            has_account_answer: false,
            account: None,
            installed: true,
            state: if instance.enabled {
                InstanceState::Ready
            } else {
                InstanceState::Off
            },
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
            keyring_probed: true,
        }
    }

    fn probe_keyring_only(&self, _instance: &HarnessInstanceConfig) -> KeyringProbe {
        KeyringProbe {
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
            keyring_probed: true,
            locked_detail: None,
            local_signin: None,
        }
    }

    fn quick_probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        self.probe(instance)
    }
}

fn write_skill(root: &Path, name: &str) -> std::path::PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
    dir
}

#[test]
fn service_syncs_system_skills_at_start_and_when_instances_change() {
    let dir = TempDir::new();
    let sys_skills = dir.0.join("usr-share-skills");
    let home = dir.0.join("home");
    let xdg = home.join(".config");
    let crowbaros = write_skill(&sys_skills, "crowbaros");

    let store = Store::open(&dir.0.join("lever.db"), unix_now()).unwrap();
    let mut log = Log::open(dir.0.join("lever.log")).unwrap();
    let settings_mgr = SettingsManager::from_file(dir.0.join("lever.json"));
    let keyring: Arc<dyn Keyring> = MemoryKeyring::unlocked();
    let factory = FakeHarnessHandle::new(Default::default()).factory();

    let mut svc = Service::with_settings(
        store,
        settings_mgr,
        Box::new(factory),
        Box::new(StubProber),
        keyring,
        None,
        dir.0.join("tool.sock"),
        Duration::from_secs(60),
        Duration::from_secs(5),
        Duration::from_secs(5),
        Duration::from_millis(50),
    );
    svc.set_skills_sync(SkillsSync::new(sys_skills, home.clone(), xdg.clone()), &mut log);

    assert_eq!(fs::read_link(home.join(".agents/skills/crowbaros")).unwrap(), crowbaros);
    assert_eq!(fs::read_link(xdg.join("opencode/skills/crowbaros")).unwrap(), crowbaros);
    assert!(!home.join(".claude").exists());

    let added = svc.handle_request(
        1,
        true,
        false,
        &json!({
            "op": "add-instance",
            "instance": {
                "id": "claude-work",
                "kind": "claude-code",
                "name": "Claude Work",
                "enabled": true,
                "program": "/bin/true",
                "config_dir": "~/.config/crowbaros/harnesses/claude-work"
            }
        }),
        &mut log,
    );
    let reply = added.reply.expect("add-instance reply");
    assert_eq!(reply["reply"], "instance", "unexpected reply: {reply}");
    svc.flush_skills_sync();
    assert_eq!(
        fs::read_link(home.join(".config/crowbaros/harnesses/claude-work/skills/crowbaros")).unwrap(),
        crowbaros
    );

    let updated = svc.handle_request(
        1,
        true,
        false,
        &json!({
            "op": "update-instance",
            "instance": {
                "id": "claude-code",
                "kind": "claude-code",
                "name": "Claude Code",
                "enabled": true,
                "program": "~/.local/bin/claude"
            }
        }),
        &mut log,
    );
    let reply = updated.reply.expect("update-instance reply");
    assert_eq!(reply["reply"], "instance", "unexpected reply: {reply}");
    svc.flush_skills_sync();
    assert_eq!(fs::read_link(home.join(".claude/skills/crowbaros")).unwrap(), crowbaros);
}

#[test]
fn a_threads_guidance_says_which_shipped_skills_are_in_place_for_its_harness() {
    let dir = TempDir::new();
    let shipped = dir.0.join("usr-share-skills");
    let home = dir.0.join("home");
    let xdg = home.join(".config");
    for (name, about) in [("crowbaros", "Use the OS."), ("council", "Ask three reviewers.")] {
        let skill = write_skill(&shipped, name);
        fs::write(
            skill.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {about}\n---\n\ndescription: not this\n"),
        )
        .unwrap();
    }
    let handle = FakeHarnessHandle::new(Default::default());
    let mut log = Log::open(dir.0.join("lever.log")).unwrap();
    let mut svc = Service::with_settings(
        Store::open(&dir.0.join("lever.db"), unix_now()).unwrap(),
        SettingsManager::from_file(dir.0.join("lever.json")),
        Box::new(handle.factory()),
        Box::new(StubProber),
        MemoryKeyring::unlocked(),
        None,
        dir.0.join("tool.sock"),
        Duration::from_secs(60),
        Duration::from_secs(5),
        Duration::from_secs(5),
        Duration::from_millis(50),
    );
    svc.set_skills_sync(SkillsSync::new(shipped, home.clone(), xdg.clone()), &mut log);
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","text":"hello","instance":"opencode"}),
            &mut log,
        )
        .reply
        .unwrap();
    let mut states = || {
        let request = json!({"op":"guidance","thread":sent["thread"]});
        assert!(svc.handle_request(2, true, false, &request, &mut log).reply.is_none());
        let deadline = std::time::Instant::now() + LIMIT;
        let reply = loop {
            if let Some(reply) = svc.on_wake(&mut log).replies.pop() {
                break reply.message;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        };
        let offered = &reply["capabilities"];
        assert!(
            offered["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool == "capture_window")
        );
        offered["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|skill| {
                let text = |key: &str| skill[key].as_str().unwrap().to_owned();
                [text("name"), text("description"), text("state")]
            })
            .collect::<Vec<_>>()
    };
    let expected = |council: &str| {
        [
            ["council", "Ask three reviewers.", council],
            ["crowbaros", "Use the OS.", "available"],
        ]
        .map(|row| row.map(str::to_owned))
        .to_vec()
    };
    assert_eq!(states(), expected("available"));
    fs::remove_file(xdg.join("opencode/skills/council")).unwrap();
    fs::remove_file(home.join(".agents/skills/council")).unwrap();
    assert_eq!(states(), expected("missing"));
    write_skill(&xdg.join("opencode/skills"), "council");
    assert_eq!(states(), expected("personal"));
}

#[test]
fn only_a_few_inspections_run_at_once_and_a_refused_one_names_what_was_asked() {
    let dir = TempDir::new();
    let mut log = Log::open(dir.0.join("lever.log")).unwrap();
    let mut svc = Service::with_settings(
        Store::open(&dir.0.join("lever.db"), unix_now()).unwrap(),
        SettingsManager::from_file(dir.0.join("lever.json")),
        Box::new(FakeHarnessHandle::new(Default::default()).factory()),
        Box::new(StubProber),
        MemoryKeyring::unlocked(),
        None,
        dir.0.join("tool.sock"),
        Duration::from_secs(60),
        Duration::from_secs(5),
        Duration::from_secs(5),
        Duration::from_millis(50),
    );
    let send = json!({"op":"send","text":"hello","instance":"opencode"});
    let sent = svc.handle_request(1, true, false, &send, &mut log).reply.unwrap();
    let request = json!({"op":"guidance","thread":sent["thread"]});
    for _ in 0..2 {
        for peer in 0..4 {
            assert!(
                svc.handle_request(peer, true, false, &request, &mut log)
                    .reply
                    .is_none()
            );
        }
        let refused = svc.handle_request(9, true, false, &request, &mut log).reply.unwrap();
        assert_eq!(refused["reply"], "guidance-refused", "{refused}");
        assert_eq!(refused["thread"], sent["thread"], "{refused}");
        let deadline = std::time::Instant::now() + LIMIT;
        let mut answered = 0;
        while answered < 4 {
            answered += svc.on_wake(&mut log).replies.len();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
