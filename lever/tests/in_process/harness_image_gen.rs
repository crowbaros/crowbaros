mod projects;

use crate::common::fake_harness::{FakeHarnessHandle, RecordedCall};
use crate::common::{LIMIT, TempDir};
use crowbar_lever::harness::{HarnessCapabilities, HarnessEvent, ModelCatalog, TurnOutcome};
use crowbar_lever::keyring::{Keyring, MemoryKeyring, ProviderKey};
use crowbar_lever::log::Log;
use crowbar_lever::probe::{InstanceProber, KeyringProbe, ProbeResult};
use crowbar_lever::service::{
    DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, Service, unix_now,
};
use crowbar_lever::settings::{LeverSettings, SettingsManager};
use crowbar_lever::store::Store;
use crowbar_protocol::lever::{
    CapabilitySettings, CapabilityTarget, HarnessInstanceConfig, HarnessKind, InstanceModelsConfig, InstanceState,
    ProviderConfig, ProviderKind, SecretValue,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct VersionProber {
    antigravity_version: Option<String>,
}

impl Default for VersionProber {
    fn default() -> Self {
        Self {
            antigravity_version: Some("1.6.1".into()),
        }
    }
}

impl InstanceProber for VersionProber {
    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        let version = match instance.kind {
            HarnessKind::Antigravity => self.antigravity_version.clone(),
            _ => Some("2.0.0".into()),
        };
        ProbeResult {
            has_account_answer: false,
            account: None,
            installed: true,
            state: if instance.enabled {
                InstanceState::Ready
            } else {
                InstanceState::Off
            },
            version,
            signed_in_as: Some("person@example.org".into()),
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
            locked_detail: None,
            keyring_probed: true,
            local_signin: None,
        }
    }
}

fn capabilities() -> HarnessCapabilities {
    HarnessCapabilities {
        supports_modes: true,
        supports_steering: true,
        supports_list_sessions: true,
        supports_load_session: true,
        supports_delete_session: true,
        supports_prompt_images: false,
        supports_prompt_documents: false,
        supports_embedded_context: false,
        ..HarnessCapabilities::default()
    }
}

fn instance(id: &str, kind: HarnessKind, name: &str) -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: id.into(),
        kind,
        name: name.into(),
        accent: kind.default_accent().into(),
        enabled: true,
        program: format!("fake-{id}"),
        config_dir: None,
        args: kind.default_args().iter().map(|s| (*s).into()).collect(),
        env: BTreeMap::new(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: InstanceModelsConfig::default(),
        watch_paths: Vec::new(),
    }
}

fn sample_png(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba([64, 148, 212, 255]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn sample_jpeg(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(width, height, image::Rgb([32, 168, 184]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)
        .unwrap();
    out
}

struct Rig {
    svc: Service,
    harness: FakeHarnessHandle,
    log: Log,
    dir: TempDir,
    seen_image_spawns: usize,
}

impl Rig {
    fn new(settings: LeverSettings, prober: VersionProber) -> Self {
        Self::with_keyring(settings, prober, MemoryKeyring::unlocked())
    }

    fn with_keyring(settings: LeverSettings, prober: VersionProber, keyring: Arc<MemoryKeyring>) -> Self {
        Self::open(TempDir::new(), SettingsManager::in_memory(settings), prober, keyring)
    }

    fn open(dir: TempDir, settings: SettingsManager, prober: VersionProber, keyring: Arc<MemoryKeyring>) -> Self {
        let store = Store::open(&dir.0.join("lever.db"), unix_now()).unwrap();
        let log = Log::open(dir.0.join("lever.log")).unwrap();
        let harness = FakeHarnessHandle::new(capabilities());
        let kr: Arc<dyn Keyring> = keyring;
        let mut svc = Service::with_settings(
            store,
            settings,
            Box::new(harness.factory()),
            Box::new(prober),
            kr,
            None,
            dir.0.join("tool.sock"),
            DEFAULT_IDLE_TIMEOUT,
            DEFAULT_STOP_TIMEOUT,
            DEFAULT_WAKE_QUIET,
            DEFAULT_DISCOVERY_DEBOUNCE,
        );
        svc.set_auto_titles(false);
        let mut rig = Self {
            svc,
            harness,
            log,
            dir,
            seen_image_spawns: 0,
        };
        rig.settle_probes();
        rig
    }

    fn settle_probes(&mut self) {
        let deadline = Instant::now() + LIMIT;
        if self
            .svc
            .handle_request(999, true, false, &json!({ "op": "instances" }), &mut self.log)
            .reply
            .is_none()
        {
            while !self
                .svc
                .on_probe_ready(&mut self.log)
                .replies
                .iter()
                .any(|reply| reply.peer_id == 999)
            {
                assert!(Instant::now() < deadline, "timed out settling instance probes");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let _ = self.capability_status(998);
    }

    fn capability_status(&mut self, peer_id: u64) -> Value {
        if let Some(reply) = self.person(peer_id, json!({ "op": "capability-status" })) {
            return reply;
        }
        let deadline = Instant::now() + LIMIT;
        while Instant::now() < deadline {
            for reply in self.svc.on_probe_ready(&mut self.log).replies {
                if reply.peer_id == peer_id {
                    return reply.message;
                }
            }
            for reply in self.svc.take_peer_replies() {
                if reply.peer_id == peer_id {
                    return reply.message;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for capability-status reply for peer {peer_id}");
    }

    fn person(&mut self, peer_id: u64, request: Value) -> Option<Value> {
        self.svc
            .handle_request(peer_id, true, false, &request, &mut self.log)
            .reply
    }

    fn tool_outcome(&mut self, peer_id: u64, request: Value) -> crowbar_lever::service::RequestOutcome {
        self.svc.handle_request(peer_id, false, true, &request, &mut self.log)
    }

    fn tool(&mut self, peer_id: u64, request: Value) -> Option<Value> {
        self.tool_outcome(peer_id, request).reply
    }

    fn read_replies(&mut self) -> Vec<(u64, Value)> {
        self.svc
            .on_harness_readable(&mut self.log)
            .replies
            .into_iter()
            .map(|r| (r.peer_id, r.message))
            .collect()
    }

    fn wake_replies(&mut self) -> Vec<(u64, Value)> {
        self.svc
            .on_wake(&mut self.log)
            .replies
            .into_iter()
            .map(|r| (r.peer_id, r.message))
            .collect()
    }

    fn wait_for_peer_reply(&mut self, peer_id: u64) -> Value {
        let deadline = Instant::now() + LIMIT;
        while Instant::now() < deadline {
            for reply in self.svc.take_peer_replies() {
                if reply.peer_id == peer_id {
                    return reply.message;
                }
            }
            for (peer, msg) in self.read_replies() {
                if peer == peer_id {
                    return msg;
                }
            }
            for (peer, msg) in self.wake_replies() {
                if peer == peer_id {
                    return msg;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for deferred reply to peer {peer_id}");
    }

    fn wait_for_staging_removed(staging_dir: &Path) {
        let deadline = Instant::now() + LIMIT;
        while staging_dir.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !staging_dir.exists(),
            "staging dir {} must be deleted",
            staging_dir.display()
        );
    }

    fn default_writable_mode(instance_id: &str) -> &'static str {
        if instance_id.contains("codex") {
            "unrestricted"
        } else if instance_id.contains("antigravity") || instance_id == "shared" {
            "auto"
        } else {
            "full-access"
        }
    }

    fn start_thread(&mut self, instance_id: &str, session_id: &str) -> (String, String, String) {
        self.start_thread_with_mode(instance_id, session_id, Self::default_writable_mode(instance_id))
    }

    fn start_thread_with_mode(&mut self, instance_id: &str, session_id: &str, mode: &str) -> (String, String, String) {
        let reply = self
            .person(
                1,
                json!({
                    "op": "send",
                    "text": "Hello",
                    "instance": instance_id,
                    "mode": mode,
                    "cwd": self.dir.0.to_string_lossy(),
                }),
            )
            .unwrap_or_else(|| self.wait_for_peer_reply(1));
        assert_eq!(reply["reply"], "sent", "{reply}");
        let thread = reply["thread"].as_str().unwrap().to_string();

        self.harness.push_event(HarnessEvent::Initialized);
        self.read_replies();
        self.harness.push_event(HarnessEvent::SessionReady {
            thread_id: thread.clone(),
            session_id: session_id.into(),
            afresh: false,
            catalog: None,
            current_model: Some("default-model".into()),
        });
        self.read_replies();
        self.harness.push_event(HarnessEvent::ModeSet {
            thread_id: thread.clone(),
            turn: Some(1),
        });
        self.read_replies();

        let servers = self.harness.mcp_servers_for(&thread);
        assert_eq!(servers.len(), 1, "thread harness receives crowbar MCP spec");
        let auth = servers[0]
            .env
            .iter()
            .find(|(k, _)| k == "CROWBAR_MCP_AUTH")
            .unwrap()
            .1
            .clone();
        let session_token = servers[0]
            .env
            .iter()
            .find(|(k, _)| k == "CROWBAR_MCP_SESSION")
            .unwrap()
            .1
            .clone();
        (thread, auth, session_token)
    }

    fn latest_image_run(&mut self) -> (String, PathBuf, PathBuf, Vec<PathBuf>) {
        let deadline = Instant::now() + LIMIT;
        loop {
            let image_spawns: Vec<_> = self
                .harness
                .launch_options()
                .into_iter()
                .filter(|(_, opts)| opts.image_generation.is_some())
                .collect();
            if image_spawns.len() > self.seen_image_spawns {
                self.seen_image_spawns = image_spawns.len();
                let (_, opts) = image_spawns.into_iter().last().unwrap();
                assert!(opts.unsaved, "ephemeral run must be unsaved");
                assert!(opts.mcp_server.is_none(), "ephemeral run must have no MCP server");
                assert!(
                    opts.wayland_display.is_none(),
                    "ephemeral run must have no Wayland socket"
                );
                let name = opts.thread_id.expect("ephemeral run name");
                let stage = opts.image_generation.expect("staging info");
                return (name, stage.staging_dir, stage.output_dir, stage.reference_paths);
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for off-loop staging spawn"
            );
            let _ = self.wake_replies();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn select_image_model(&mut self, run_name: &str, session_id: &str) {
        self.harness.push_event(HarnessEvent::Initialized);
        self.read_replies();
        self.harness.push_event(HarnessEvent::SessionReady {
            thread_id: run_name.into(),
            session_id: session_id.into(),
            afresh: false,
            catalog: None,
            current_model: Some("default-session-model".into()),
        });
        self.read_replies();

        assert!(
            self.harness.calls().iter().any(|call| matches!(
                call,
                RecordedCall::SetSessionModel {
                    thread_id,
                    session_id: sid,
                    model,
                    ..
                } if thread_id == run_name && sid == session_id && model == "gemini-4-neon"
            )),
            "ephemeral Antigravity run must explicitly select gemini-4-neon"
        );
    }

    fn drive_image_run_to_prompt(&mut self, run_name: &str, session_id: &str) -> String {
        self.select_image_model(run_name, session_id);
        self.harness.push_event(HarnessEvent::ModelSet {
            thread_id: run_name.into(),
            turn: None,
            model: "gemini-4-neon".into(),
            catalog: Some(ModelCatalog {
                supported: true,
                models: Vec::new(),
                efforts: Default::default(),
                switches: Default::default(),
                default_model: Some("gemini-4-neon".into()),
                modes: Vec::new(),
                forbidden: Vec::new(),
                access_source: None,
                requires_mode: false,
            }),
        });
        self.read_replies();

        assert!(self.harness.mcp_servers_for(run_name).is_empty());

        let deadline = Instant::now() + LIMIT;
        loop {
            if let Some(text) = self.harness.calls().into_iter().rev().find_map(|call| match call {
                RecordedCall::SendPrompt { thread_id, text, .. } if thread_id == run_name => Some(text),
                _ => None,
            }) {
                return text;
            }
            assert!(Instant::now() < deadline, "no ephemeral image prompt");
            assert!(self.wake_replies().is_empty());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn generated(&self, run: &str) {
        self.harness.push_event(HarnessEvent::Act {
            thread_id: run.into(),
            harness_call_id: "image-tool".into(),
            is_new: true,
            kind: Some("other".into()),
            title: Some("Run generate_image".into()),
            state: Some("done".into()),
            detail: None,
        });
    }

    fn thread_count(&self) -> i64 {
        let conn = rusqlite::Connection::open(self.dir.0.join("lever.db")).unwrap();
        conn.query_row("SELECT COUNT(*) FROM threads", [], |r| r.get(0))
            .unwrap()
    }
}

fn default_antigravity_settings() -> LeverSettings {
    LeverSettings {
        instances: vec![
            instance("opencode", HarnessKind::OpenCode, "OpenCode"),
            instance("claude-code", HarnessKind::ClaudeCode, "Claude Code"),
            instance("builtin-codex", HarnessKind::Codex, "Codex"),
            instance("builtin-antigravity", HarnessKind::Antigravity, "Antigravity"),
        ],
        providers: Vec::new(),
        capabilities: CapabilitySettings {
            image_generation: CapabilityTarget::Auto,
        },
        ..LeverSettings::default()
    }
}

#[test]
fn the_model_acknowledgement_must_belong_to_the_ephemeral_session_before_sending_the_brief() {
    for turn in [Some(1), None] {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
        let (_, auth, session) = rig.start_thread("opencode", "main");
        let call = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"generate_image",
            "arguments":{"prompt":"A paper kite"}});
        assert!(rig.tool(72, call).is_none());
        let (name, staging, _, _) = rig.latest_image_run();
        rig.select_image_model(&name, "draw");
        rig.harness.push_event(HarnessEvent::ModelSet {
            thread_id: name.clone(),
            turn,
            model: "gemini-4-neon".into(),
            catalog: turn.map(|_| ModelCatalog {
                supported: true,
                models: Vec::new(),
                efforts: Default::default(),
                switches: Default::default(),
                default_model: Some("gemini-4-neon".into()),
                modes: Vec::new(),
                forbidden: Vec::new(),
                access_source: None,
                requires_mode: false,
            }),
        });
        assert!(rig.read_replies().is_empty());
        assert!(
            !rig.harness
                .calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt {thread_id,..} if thread_id == &name))
        );
        assert!(rig.harness.calls().contains(&RecordedCall::DeleteSession {
            thread_id: name.clone(),
            session_id: "draw".into()
        }));
        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: name,
            result: Ok(()),
        });
        let reply = rig.wait_for_peer_reply(72);
        assert_eq!(reply["ok"], false, "{reply}");
        let message = reply["text"].as_str().unwrap();
        assert!(message.contains("Harness") && message.contains("model"), "{message}");
        Rig::wait_for_staging_removed(&staging);
    }
}

#[test]
fn disabling_images_while_preparing_the_brief_prevents_a_harness_launch() {
    let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
    assert!(
        rig.person(7, json!({"op":"generate-image","prompt":"A paper kite"}))
            .is_none()
    );
    let off = rig
        .person(
            8,
            json!({"op":"set-capabilities","capabilities":{"image_generation":{"mode":"off"}}}),
        )
        .unwrap();
    assert_eq!(off["image_generation"]["state"], "off", "{off}");
    let reply = rig.wait_for_peer_reply(7);
    assert_eq!(reply["code"], "refused", "{reply}");
    assert!(
        rig.harness
            .launch_options()
            .iter()
            .all(|(_, opts)| opts.image_generation.is_none())
    );
    assert_eq!(rig.thread_count(), 0);
}

#[test]
fn exiting_with_a_completed_prompt_leaves_the_reply_to_the_publication_worker() {
    let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
    let output = rig.dir.0.join("kite.png");
    let request = json!({
        "op": "generate-image", "request_id": "leaving", "prompt": "A paper kite", "output_path": output
    });
    assert!(rig.person(71, request).is_none());
    let (run, staging, folder, _) = rig.latest_image_run();
    rig.drive_image_run_to_prompt(&run, "last-prompt");
    let png = sample_png(18, 12);
    fs::write(folder.join("kite.png"), &png).unwrap();
    rig.generated(&run);
    rig.harness.push_events([
        HarnessEvent::PromptFinished {
            thread_id: run.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
        HarnessEvent::Exited,
    ]);
    rig.harness.mark_exited(&run);

    let mut replies = rig.wake_replies();
    if replies.is_empty() {
        replies.push((71, rig.wait_for_peer_reply(71)));
    }
    Rig::wait_for_staging_removed(&staging);
    replies.extend(rig.wake_replies());
    let [(peer, reply)] = replies.as_slice() else {
        panic!("expected one reply, got {replies:?}");
    };
    assert_eq!(*peer, 71);
    assert_eq!(reply["reply"], "generated-image", "{reply}");
    assert_eq!(reply["request_id"], "leaving");
    assert_eq!(reply["provider"], "builtin-antigravity");
    assert_eq!(reply["model"], "gemini-4-neon");
    assert_eq!(fs::read(output).unwrap(), png);
    assert_eq!(rig.thread_count(), 0);
}

#[test]
fn person_socket_ephemeral_run_validates_publishes_cleans_up_and_writes_zero_threads() {
    let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());

    let status = rig.capability_status(1);
    assert_eq!(status["reply"], "capability-status");
    assert_eq!(status["image_generation"]["state"], "ready");
    assert_eq!(status["image_generation"]["resolved"]["kind"], "harness");
    assert_eq!(
        status["image_generation"]["resolved"]["instance"],
        "builtin-antigravity"
    );
    assert_eq!(status["image_generation"]["resolved"]["model"], "gemini-4-neon");
    assert_eq!(
        status["image_generation"]["resolved"]["capability_label"],
        "image-generator"
    );
    assert_eq!(status["image_generation"]["harnesses"][0]["model"], "gemini-4-neon");
    assert_eq!(
        status["image_generation"]["harnesses"][0]["capability_label"],
        "image-generator"
    );

    let ref_path = rig.dir.0.join("ref-input.png");
    let ref_bytes = sample_png(8, 8);
    fs::write(&ref_path, &ref_bytes).unwrap();

    let immediate = rig.person(
        7,
        json!({
            "op": "generate-image",
            "request_id": "req-1",
            "prompt": "A serene night fjord wallpaper",
            "reference_images": [ref_path.to_string_lossy()],
            "aspect_ratio": "16:9",
            "size": "2K",
        }),
    );
    assert!(immediate.is_none());

    let (run_name, staging_dir, _output_dir, staged_refs) = rig.latest_image_run();
    assert!(staging_dir.exists());
    assert_eq!(fs::metadata(&staging_dir).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(staged_refs.len(), 1);
    assert_eq!(fs::read(&staged_refs[0]).unwrap(), ref_bytes);
    assert_eq!(
        fs::metadata(&staged_refs[0]).unwrap().permissions().mode() & 0o777,
        0o400
    );

    let prompt = rig.drive_image_run_to_prompt(&run_name, "ephem-sess-1");
    assert!(prompt.contains("A serene night fjord wallpaper"));
    assert!(prompt.contains("generate_image"));
    assert!(prompt.contains("IMAGE_PATH:"));
    assert!(prompt.contains("16:9"));
    assert!(prompt.contains("2K"));
    assert!(prompt.contains(&staged_refs[0].to_string_lossy().into_owned()));

    rig.harness.push_events([
        HarnessEvent::Act {
            thread_id: run_name.clone(),
            harness_call_id: "img-call-1".into(),
            is_new: true,
            kind: Some("other".into()),
            title: Some("generate_image".into()),
            state: Some("running".into()),
            detail: None,
        },
        HarnessEvent::Act {
            thread_id: run_name.clone(),
            harness_call_id: "img-call-1".into(),
            is_new: false,
            kind: None,
            title: None,
            state: Some("done".into()),
            detail: None,
        },
    ]);
    rig.read_replies();

    let brain_dir = staging_dir.join(".gemini/antigravity-cli/brain/ephem-sess-1");
    fs::create_dir_all(&brain_dir).unwrap();
    let brain_file = brain_dir.join("generated.jpg");
    let generated_jpeg = sample_jpeg(12, 8);
    fs::write(&brain_file, &generated_jpeg).unwrap();

    rig.harness.push_events([
        HarnessEvent::TextChunk {
            thread_id: run_name.clone(),
            text: format!("IMAGE_PATH: {}\n", brain_file.display()),
        },
        HarnessEvent::PromptFinished {
            thread_id: run_name.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    assert!(rig.read_replies().is_empty());
    assert!(rig.harness.calls().contains(&RecordedCall::DeleteSession {
        thread_id: run_name.clone(),
        session_id: "ephem-sess-1".into(),
    }));

    rig.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: run_name,
        result: Ok(()),
    });
    let reply = rig.wait_for_peer_reply(7);
    assert_eq!(reply["reply"], "generated-image", "{reply}");
    assert_eq!(reply["request_id"], "req-1");
    assert_eq!(reply["mime_type"], "image/jpeg");
    assert_eq!(reply["width"], 12);
    assert_eq!(reply["height"], 8);
    assert_eq!(reply["provider"], "builtin-antigravity");
    assert_eq!(reply["model"], "gemini-4-neon");
    assert_eq!(reply["sha256"].as_str().unwrap().len(), 64);

    let published = PathBuf::from(reply["path"].as_str().unwrap());
    assert!(published.starts_with(rig.dir.0.join("generated-images")));
    assert_eq!(fs::read(&published).unwrap(), generated_jpeg);
    assert_eq!(fs::metadata(&published).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(rig.dir.0.join("generated-images"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );

    Rig::wait_for_staging_removed(&staging_dir);
    assert_eq!(rig.thread_count(), 0, "ephemeral run must write zero thread records");
    let listed = rig.person(1, json!({ "op": "list" })).unwrap();
    assert_eq!(listed["threads"].as_array().unwrap().len(), 0);
}

#[test]
fn permissions_unexpected_tools_subagents_and_harness_errors_fail_closed_without_leak() {
    for (label, kind, title, path) in [
        ("shell", "execute", "Run bash SECRET_TITLE", None),
        ("unshared-read", "read", "Read secret", Some("/etc/passwd")),
        (
            "staging-write",
            "write",
            "Write staged output",
            Some("output/generated.png"),
        ),
        ("subagent-perm", "other", "Start subagent · image-generator", None),
    ] {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
        let out_path = rig.dir.0.join(format!("out-{label}.png"));
        assert!(
            rig.person(
                9,
                json!({
                    "op": "generate-image",
                    "request_id": format!("req-{label}"),
                    "prompt": "Draw a mountain",
                    "output_path": out_path.to_string_lossy(),
                }),
            )
            .is_none()
        );
        let (run_name, staging_dir, _, _) = rig.latest_image_run();
        rig.drive_image_run_to_prompt(&run_name, "sess-deny");

        rig.harness.push_event(HarnessEvent::PermissionRequested {
            thread_id: run_name.clone(),
            harness_subagent_id: None,
            subagent_title: None,
            handle: 42,
            harness_call_id: "bad-call".into(),
            kind: Some(kind.into()),
            title: title.into(),
            detail: Some("sensitive-detail".into()),
            path: path.map(str::to_owned),
            answers: vec![("once".into(), "Allow once".into())],
            questions: Vec::new(),
        });
        rig.read_replies();

        assert!(
            rig.harness.calls().contains(&RecordedCall::AnswerPermission {
                handle: 42,
                answer: None,
            }),
            "{label}: every permission request must be denied"
        );
        assert!(
            rig.harness.calls().contains(&RecordedCall::CancelSession {
                session_id: "sess-deny".into(),
            }),
            "{label}: session must be cancelled after permission request"
        );

        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run_name,
            result: Ok(()),
        });
        let reply = rig.wait_for_peer_reply(9);
        assert_eq!(reply["reply"], "error", "{label}: {reply}");
        assert_eq!(reply["code"], "refused", "{label}: {reply}");
        let msg = reply["message"].as_str().unwrap_or_default();
        assert!(!msg.contains(title), "{label}: must not echo permission title: {msg}");
        assert!(!msg.contains("/etc/passwd"), "{label}: must not echo path: {msg}");
        assert!(!out_path.exists(), "{label}: no output file may be written");
        Rig::wait_for_staging_removed(&staging_dir);
        assert_eq!(rig.thread_count(), 0);
    }

    for (label, events) in [
        (
            "unexpected-read-act",
            vec![HarnessEvent::Act {
                thread_id: String::new(),
                harness_call_id: "c-read".into(),
                is_new: true,
                kind: Some("read".into()),
                title: Some("read_file /etc/shadow".into()),
                state: Some("running".into()),
                detail: None,
            }],
        ),
        (
            "second-tool-call",
            vec![
                HarnessEvent::Act {
                    thread_id: String::new(),
                    harness_call_id: "c-1".into(),
                    is_new: true,
                    kind: Some("other".into()),
                    title: Some("generate_image".into()),
                    state: Some("done".into()),
                    detail: None,
                },
                HarnessEvent::Act {
                    thread_id: String::new(),
                    harness_call_id: "c-2".into(),
                    is_new: true,
                    kind: Some("other".into()),
                    title: Some("generate_image".into()),
                    state: Some("running".into()),
                    detail: None,
                },
            ],
        ),
        (
            "unexpected-subagent",
            vec![HarnessEvent::SubagentUpdated {
                thread_id: String::new(),
                harness_subagent_id: "sub-1".into(),
                title: Some("image-generator".into()),
                state: Some("running".into()),
                error: None,
                launch: Some(Default::default()),
            }],
        ),
    ] {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
        let out_path = rig.dir.0.join(format!("out-{label}.png"));
        assert!(
            rig.person(
                10,
                json!({
                    "op": "generate-image",
                    "request_id": format!("req-{label}"),
                    "prompt": "Draw a valley",
                    "output_path": out_path.to_string_lossy(),
                }),
            )
            .is_none()
        );
        let (run_name, staging_dir, _, _) = rig.latest_image_run();
        rig.drive_image_run_to_prompt(&run_name, "sess-act");

        for mut ev in events {
            match &mut ev {
                HarnessEvent::Act { thread_id, .. } | HarnessEvent::SubagentUpdated { thread_id, .. } => {
                    *thread_id = run_name.clone();
                }
                _ => {}
            }
            rig.harness.push_event(ev);
        }
        rig.read_replies();
        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run_name,
            result: Ok(()),
        });
        let reply = rig.wait_for_peer_reply(10);
        assert_eq!(reply["reply"], "error", "{label}: {reply}");
        assert_eq!(reply["code"], "refused", "{label}: {reply}");
        assert!(!reply["message"].as_str().unwrap_or_default().contains("/etc/shadow"));
        assert!(!out_path.exists());
        Rig::wait_for_staging_removed(&staging_dir);
    }

    {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
        assert!(
            rig.person(
                11,
                json!({
                    "op": "generate-image",
                    "request_id": "req-err-sanitize",
                    "prompt": "Trigger failure",
                }),
            )
            .is_none()
        );
        let (run_name, staging_dir, _, _) = rig.latest_image_run();
        rig.drive_image_run_to_prompt(&run_name, "sess-err");
        rig.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: run_name.clone(),
            turn: 1,
            outcome: TurnOutcome::Failed("SECRET_INTERNAL_TRACE /private/staging/path".into()),
        });
        rig.read_replies();
        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run_name,
            result: Ok(()),
        });
        let reply = rig.wait_for_peer_reply(11);
        assert_eq!(reply["reply"], "error", "{reply}");
        let msg = reply["message"].as_str().unwrap_or_default();
        assert!(!msg.contains("SECRET_INTERNAL_TRACE"), "{msg}");
        assert!(!msg.contains("/private/staging/path"), "{msg}");
        Rig::wait_for_staging_removed(&staging_dir);
    }
}

#[test]
fn a_closed_harness_input_finishes_the_run_without_waiting_for_output_or_timeout() {
    use crowbar_lever::service::HarnessKey;
    let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
    let (_, auth, session) = rig.start_thread("opencode", "main");
    let call = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"generate_image",
        "arguments":{"prompt":"Island"}});
    assert!(rig.tool(71, call).is_none());
    let (name, staging, _, _) = rig.latest_image_run();
    rig.harness.push_event(HarnessEvent::Initialized);
    rig.read_replies();
    rig.harness.close_input(&name);
    let run = HarnessKey::ImageGen(name.strip_prefix("image-gen-").unwrap().parse().unwrap());
    let effects = rig.svc.frames_on_harness_writable_for(&run, &mut rig.log);
    let reply = effects.replies.iter().find(|r| r.peer_id == 71).unwrap();
    let message = serde_json::to_value(&reply.message).unwrap();
    assert_eq!(message["ok"], false);
    assert!(message["text"].as_str().unwrap().contains("Harness"));
    assert!(!effects.broadcasts.is_empty());
    assert!(
        rig.svc
            .frames_on_harness_writable_for(&run, &mut rig.log)
            .replies
            .is_empty()
    );
    assert!(rig.harness.calls().contains(&RecordedCall::KilledTree));
    Rig::wait_for_staging_removed(&staging);
}

#[test]
fn a_native_file_requires_a_successful_generator_act() {
    for (state, turn) in [(None, 1), (Some("working"), 1), (Some("failed"), 1), (Some("done"), 2)] {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
        let path = rig.dir.0.join("missing-act.png");
        assert!(
            rig.person(
                15,
                json!({"op":"generate-image","prompt":"Green hills","output_path":path})
            )
            .is_none()
        );
        let (run, staging, output, _) = rig.latest_image_run();
        rig.drive_image_run_to_prompt(&run, "missing-act");
        fs::write(output.join("result.png"), sample_png(8, 8)).unwrap();
        if let Some(state) = state {
            rig.harness.push_event(HarnessEvent::Act {
                thread_id: run.clone(),
                harness_call_id: "image-tool".into(),
                is_new: true,
                kind: Some("other".into()),
                title: Some("Run generate_image".into()),
                state: Some(state.into()),
                detail: None,
            });
        }
        rig.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: run.clone(),
            turn,
            outcome: TurnOutcome::Done,
        });
        rig.read_replies();
        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run,
            result: Ok(()),
        });
        let reply = rig.wait_for_peer_reply(15);
        assert_eq!(reply["reply"], "error", "{state:?} {turn} {reply}");
        if state == Some("failed") {
            assert!(reply["message"].as_str().unwrap().contains("image tool failed"));
        }
        assert!(!path.exists());
        Rig::wait_for_staging_removed(&staging);
    }
}

#[test]
fn a_native_publication_cannot_be_reported_as_cancelled_before_its_reply() {
    let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
    let path = rig.dir.0.join("complete.png");
    assert!(
        rig.person(
            15,
            json!({"op":"generate-image","prompt":"A boat","request_id":"complete","output_path":path})
        )
        .is_none()
    );
    let (run, staging, output, _) = rig.latest_image_run();
    rig.drive_image_run_to_prompt(&run, "complete");
    let bytes = sample_png(8, 8);
    fs::write(output.join("result.png"), &bytes).unwrap();
    rig.generated(&run);
    rig.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: run.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    rig.read_replies();
    rig.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: run,
        result: Ok(()),
    });
    assert!(rig.read_replies().is_empty());
    let deadline = Instant::now() + LIMIT;
    while !path.exists() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let cancel = rig
        .person(16, json!({"op":"cancel-capability","request_id":"complete"}))
        .unwrap();
    assert_eq!(cancel["code"], "no-request", "{cancel}");
    assert_eq!(rig.wait_for_peer_reply(15)["reply"], "generated-image");
    assert_eq!(fs::read(path).unwrap(), bytes);
    Rig::wait_for_staging_removed(&staging);
}

#[test]
fn cancel_capability_stop_all_and_timeout_cleanup_staging_and_discard_late_output() {
    {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
        let out_path = rig.dir.0.join("cancelled.png");
        assert!(
            rig.person(
                5,
                json!({
                    "op": "generate-image",
                    "request_id": "cancel-me",
                    "prompt": "A misty harbor",
                    "output_path": out_path.to_string_lossy(),
                }),
            )
            .is_none()
        );
        let (run_name, staging_dir, output_dir, _) = rig.latest_image_run();
        rig.drive_image_run_to_prompt(&run_name, "sess-cancel");

        let cancel_reply = rig
            .person(6, json!({ "op": "cancel-capability", "request_id": "cancel-me" }))
            .unwrap();
        assert_eq!(cancel_reply["reply"], "ok", "{cancel_reply}");

        fs::write(output_dir.join("generated.png"), sample_png(8, 8)).unwrap();
        rig.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: run_name.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run_name,
            result: Ok(()),
        });
        let reply = rig.wait_for_peer_reply(5);
        assert_eq!(reply["reply"], "error");
        assert_eq!(reply["code"], "cancelled");
        let _ = rig.read_replies();
        assert!(!out_path.exists(), "late output after cancel must never be published");
        Rig::wait_for_staging_removed(&staging_dir);
    }

    {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
        let out_path = rig.dir.0.join("stopped-all.png");
        assert!(
            rig.person(
                11,
                json!({
                    "op": "generate-image",
                    "request_id": "stop-all-req",
                    "prompt": "A glowing lantern",
                    "output_path": out_path.to_string_lossy(),
                }),
            )
            .is_none()
        );
        let (run_name, staging_dir, output_dir, _) = rig.latest_image_run();
        rig.drive_image_run_to_prompt(&run_name, "sess-stop-all");

        let stop_reply = rig.person(12, json!({ "op": "stop-all" })).unwrap();
        assert_eq!(stop_reply["reply"], "ok", "{stop_reply}");

        fs::write(output_dir.join("generated.png"), sample_png(8, 8)).unwrap();
        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run_name,
            result: Ok(()),
        });
        let reply = rig.wait_for_peer_reply(11);
        assert_eq!(reply["reply"], "error");
        assert_eq!(reply["code"], "cancelled");
        let _ = rig.read_replies();
        assert!(!out_path.exists());
        Rig::wait_for_staging_removed(&staging_dir);
    }

    for late_completion in [false, true] {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
        let out_path = rig.dir.0.join("timed-out.png");
        assert!(
            rig.person(
                15,
                json!({
                    "op": "generate-image",
                    "request_id": "timeout-req",
                    "prompt": "A slow render",
                    "output_path": out_path.to_string_lossy(),
                }),
            )
            .is_none()
        );
        let (run_name, staging_dir, output, _) = rig.latest_image_run();
        rig.drive_image_run_to_prompt(&run_name, "sess-timeout");

        rig.svc.expire_image_generation_for_test();
        if late_completion {
            fs::write(output.join("generated.png"), sample_png(8, 8)).unwrap();
            rig.generated(&run_name);
            rig.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: run_name.clone(),
                turn: 1,
                outcome: TurnOutcome::Done,
            });
            assert!(rig.read_replies().is_empty());
        } else {
            let _ = rig.wake_replies();
        }
        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run_name,
            result: Ok(()),
        });
        let reply = rig.wait_for_peer_reply(15);
        assert_eq!(reply["reply"], "error");
        assert!(reply["message"].as_str().unwrap_or_default().contains("timed out"));
        assert!(!out_path.exists());
        Rig::wait_for_staging_removed(&staging_dir);
    }
}

#[test]
fn in_thread_deferral_matrix_and_cross_harness_mcp_execution() {
    {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());

        let (_agy_tid, agy_auth, agy_session) = rig.start_thread("builtin-antigravity", "agy-thread-sess");
        let agy_tools = rig
            .tool(20, json!({ "op": "mcp-list-tools", "auth": agy_auth }))
            .unwrap();
        let agy_names: Vec<&str> = agy_tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(
            !agy_names.contains(&"generate_image"),
            "Antigravity thread must omit generate_image when Antigravity is the resolved backend"
        );

        let spawns_before = rig.harness.spawns();
        let deferred = rig
            .tool(
                21,
                json!({
                    "op": "mcp-call",
                    "auth": agy_auth,
                    "session": agy_session,
                    "tool": "generate_image",
                    "arguments": { "prompt": "Should defer" },
                }),
            )
            .unwrap();
        assert_eq!(deferred["reply"], "mcp-result");
        assert_eq!(deferred["ok"], false);
        assert!(deferred["text"].as_str().unwrap().contains("native 'generate_image'"));
        assert_eq!(
            rig.harness.spawns(),
            spawns_before,
            "deferred call must never spawn a second Antigravity instance"
        );

        for (idx, inst_id) in ["claude-code", "builtin-codex", "opencode"].into_iter().enumerate() {
            let mode = match inst_id {
                "builtin-codex" => "workspace-write",
                "claude-code" => "ask-first",
                _ => "full-access",
            };
            let (tid, auth, session) = rig.start_thread_with_mode(inst_id, &format!("sess-{inst_id}"), mode);
            let list = rig
                .tool(30 + idx as u64, json!({ "op": "mcp-list-tools", "auth": auth }))
                .unwrap();
            let names: Vec<&str> = list["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["name"].as_str())
                .collect();
            assert!(
                names.contains(&"generate_image"),
                "{inst_id} thread must expose generate_image when Antigravity is available"
            );

            {
                let threads_before = rig.thread_count();
                let out_path = rig.dir.0.join(format!("from-{inst_id}.png"));
                let request = json!({
                    "op": "mcp-call",
                    "auth": auth,
                    "session": session,
                    "tool": "generate_image",
                    "arguments": {
                        "prompt": "A geometric sunrise icon",
                        "output_path": out_path.to_string_lossy(),
                    },
                });
                let spawns_before = rig.harness.spawns();
                if mode == "full-access" {
                    let call = rig.tool(50, request);
                    assert!(call.is_none(), "{inst_id} must generate asynchronously: {call:?}");
                } else {
                    for answer in ["no", "once"] {
                        let outcome = rig.tool_outcome(50, request.clone());
                        assert!(outcome.reply.is_none(), "{inst_id} {:?}", outcome.reply);
                        assert_eq!(rig.harness.spawns(), spawns_before);
                        let card = &outcome
                            .broadcasts
                            .iter()
                            .find(|b| b.message["event"] == "request")
                            .unwrap()
                            .message;
                        let detail = card["detail"].as_str().unwrap();
                        for field in [
                            "Harness    Antigravity (builtin-antigravity)",
                            "Capability    image-generator",
                            "Model    gemini-4-neon",
                            "A geometric sunrise icon",
                            out_path.to_str().unwrap(),
                        ] {
                            assert!(detail.contains(field), "{detail}");
                        }
                        let ack = rig
                            .person(
                                56,
                                json!({
                                    "op":"answer","thread":tid,"request":card["request"],"answer":answer
                                }),
                            )
                            .unwrap();
                        assert_eq!(ack["reply"], "ok", "{ack}");
                        if answer == "no" {
                            assert_eq!(rig.wait_for_peer_reply(50)["ok"], false);
                            assert_eq!(rig.harness.spawns(), spawns_before);
                            assert!(!out_path.exists());
                        }
                    }
                }

                let (run_name, staging_dir, output_dir, _) = rig.latest_image_run();
                rig.drive_image_run_to_prompt(&run_name, &format!("ephem-from-{inst_id}"));
                let png = sample_png(10, 10);
                fs::write(output_dir.join("generated.png"), &png).unwrap();
                rig.generated(&run_name);
                rig.harness.push_event(HarnessEvent::PromptFinished {
                    thread_id: run_name.clone(),
                    turn: 1,
                    outcome: TurnOutcome::Done,
                });
                assert!(rig.read_replies().is_empty());
                rig.harness.push_event(HarnessEvent::SessionDeleted {
                    thread_id: run_name,
                    result: Ok(()),
                });
                let reply = rig.wait_for_peer_reply(50);
                assert_eq!(reply["reply"], "mcp-result");
                assert_eq!(reply["ok"], true, "{reply}");
                let payload: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
                assert_eq!(payload["path"], out_path.to_string_lossy().as_ref());
                assert_eq!(payload["provider"], "builtin-antigravity");
                assert_eq!(reply["image"]["mime_type"], "image/png");
                assert_eq!(fs::read(&out_path).unwrap(), png);
                Rig::wait_for_staging_removed(&staging_dir);
                assert_eq!(
                    rig.thread_count(),
                    threads_before,
                    "ephemeral run from MCP must add zero thread records"
                );
                let db = rusqlite::Connection::open(rig.dir.0.join("lever.db")).unwrap();
                let act_detail: String = db
                    .query_row(
                        "SELECT detail FROM acts WHERE thread_id=?1 AND turn_number=1 AND kind='generate_image' AND state='done'",
                        [&tid],
                        |row| row.get(0),
                    )
                    .unwrap();
                let act_json: Value = serde_json::from_str(&act_detail).unwrap();
                assert_eq!(act_json["status"], "done");
                assert_eq!(act_json["provider"], "builtin-antigravity");
                assert_eq!(act_json["sha256"], payload["sha256"]);
                let resumed = rig
                    .svc
                    .handle_request(51, false, false, &json!({"op":"resume","thread":tid}), &mut rig.log)
                    .reply
                    .unwrap();
                let acts = resumed["turns"][0]["acts"].as_array().unwrap();
                let mut completed = acts.iter().filter(|a| a.get("generated_image").is_some());
                let act = completed.next().unwrap();
                assert!(completed.next().is_none());
                let image = &act["generated_image"];
                assert_eq!(image["source"], json!({"harness":"Antigravity"}));
                assert_eq!(image["model"], "gemini-4-neon");
                assert_eq!(image["width"], 10);
                assert!(image["thumbnail_base64"].as_str().is_some_and(|s| !s.is_empty()));
                assert!(!act.to_string().contains(out_path.to_str().unwrap()));
                assert!(act.get("detail").is_none());
            }

            if inst_id == "opencode" {
                let out_path = rig.dir.0.join("stopped-thread.png");
                assert!(
                    rig.tool(
                        60,
                        json!({
                            "op": "mcp-call",
                            "auth": auth,
                            "session": session,
                            "tool": "generate_image",
                            "arguments": {
                                "prompt": "Interrupted wallpaper",
                                "output_path": out_path.to_string_lossy(),
                            },
                        }),
                    )
                    .is_none()
                );
                let (run_name, staging_dir, output_dir, _) = rig.latest_image_run();
                rig.drive_image_run_to_prompt(&run_name, "ephem-stop-thread");

                let stop = rig.person(61, json!({ "op": "stop", "thread": tid })).unwrap();
                assert_eq!(stop["reply"], "ok", "{stop}");
                fs::write(output_dir.join("generated.png"), sample_png(6, 6)).unwrap();
                rig.harness.push_event(HarnessEvent::SessionDeleted {
                    thread_id: run_name,
                    result: Ok(()),
                });
                let reply = rig.wait_for_peer_reply(60);
                assert_eq!(reply["reply"], "mcp-result");
                assert_eq!(reply["ok"], false);
                let _ = rig.read_replies();
                assert!(!out_path.exists());
                Rig::wait_for_staging_removed(&staging_dir);
            }
        }
    }

    for (prov_id, prov_kind, base_url, needs_key) in [
        ("openai", ProviderKind::OpenaiImages, None, true),
        ("gemini", ProviderKind::GoogleGemini, None, true),
        (
            "local-flux",
            ProviderKind::OpenaiImages,
            Some("http://127.0.0.1:8080"),
            false,
        ),
    ] {
        let mut settings = default_antigravity_settings();
        let provider = ProviderConfig {
            id: prov_id.into(),
            kind: prov_kind,
            name: format!("Provider {prov_id}"),
            base_url: base_url.map(str::to_owned),
            api_key_secret: needs_key.then(|| "API_KEY".into()),
            default_model: Some("test-image-model".into()),
            models: Vec::new(),
            enabled: true,
            allow_insecure_http: false,
        };
        let keyring = MemoryKeyring::unlocked();
        if needs_key {
            let key = ProviderKey::for_provider(&provider).unwrap();
            keyring
                .set_provider_secret(&key, &SecretValue::new("test-fixture-key"))
                .unwrap();
        }
        settings.providers.push(provider);
        settings.capabilities.image_generation = CapabilityTarget::Provider {
            provider: prov_id.into(),
            model: None,
        };
        let mut rig = Rig::with_keyring(settings, VersionProber::default(), keyring);
        let (_agy_tid, agy_auth, agy_session) = rig.start_thread("builtin-antigravity", "agy-prov-sess");
        let list = rig
            .tool(70, json!({ "op": "mcp-list-tools", "auth": agy_auth }))
            .unwrap();
        let tool = list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "generate_image")
            .unwrap_or_else(|| panic!("Antigravity thread must expose generate_image for provider {prov_id}"));
        assert!(
            tool["description"]
                .as_str()
                .unwrap()
                .contains("Prefer this tool over your built-in image generator"),
            "Antigravity thread should be steered to Lever's configured Provider {prov_id}"
        );
        let spawns = rig.harness.spawns();
        for (peer, backend) in [(71, Some("harness")), (72, None)] {
            let mut args = json!({"prompt":"Island", "provider":"builtin-antigravity"});
            if let Some(backend) = backend {
                args["backend"] = json!(backend);
            }
            let outcome = rig.tool_outcome(
                peer,
                json!({
                    "op":"mcp-call", "auth":agy_auth, "session":agy_session,
                    "tool":"generate_image", "arguments":args
                }),
            );
            assert!(
                outcome.broadcasts.is_empty(),
                "self-targeting must not ask for approval"
            );
            let refusal = outcome.reply.expect("self-targeted generation must defer");
            assert_eq!(refusal["ok"], false);
            assert!(
                refusal["text"].as_str().unwrap().contains("native 'generate_image'"),
                "{refusal}"
            );
            assert_eq!(rig.harness.spawns(), spawns);
        }
    }
}

#[test]
fn a_harness_wallpaper_offer_expires_on_the_next_turn_even_with_the_same_destination() {
    let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
    let (thread, _, _) = rig.start_thread_with_mode("opencode", "artwork", "ask-first");
    let status = |rig: &mut Rig| {
        rig.svc
            .handle_thread_request(
                81,
                true,
                &thread,
                &json!({"op":"thread-image-status","thread":thread}),
                &mut rig.log,
            )
            .reply
            .unwrap()
    };
    let first = status(&mut rig);
    assert_eq!(first["state"], "ready", "{first}");
    assert_eq!(first["target"]["instance"], "builtin-antigravity");
    assert_eq!(first["target"]["model"], "gemini-4-neon");
    assert_eq!(first["target"]["capability_label"], "image-generator");
    assert!(first.get("endpoint").is_none());
    assert_eq!(first["revision"].as_str().unwrap().len(), 64);
    assert_eq!(status(&mut rig), first);

    rig.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    rig.read_replies();
    assert_eq!(status(&mut rig)["code"], "unauthorized");
    let sent = rig
        .person(1, json!({"op":"send","text":"An edit","thread":thread}))
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    let second = status(&mut rig);
    assert_eq!(second["state"], "ready", "{second}");
    assert_eq!(second["target"], first["target"]);
    assert_eq!(second["revision"].as_str().unwrap().len(), 64);
    assert_ne!(second["revision"], first["revision"]);
}

#[test]
fn antigravity_uses_the_pinned_gemini_provider_for_an_image_and_its_edit_and_restores_both_previews() {
    use crate::capabilities::{read_http_request, write_json_response};
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use crowbar_lever::settings::write_settings_file;
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let dir = TempDir::new();
    let file = dir.0.join("lever.json");
    let keyring = MemoryKeyring::unlocked();
    let provider = ProviderConfig {
        id: "coast".into(),
        kind: ProviderKind::GoogleGemini,
        name: "Studio".into(),
        base_url: Some(format!("http://{}", listener.local_addr().unwrap())),
        api_key_secret: Some("API_KEY".into()),
        default_model: Some("unselected".into()),
        models: vec![],
        enabled: true,
        allow_insecure_http: false,
    };
    let key = ProviderKey::for_provider(&provider).unwrap();
    keyring
        .set_provider_secret(&key, &SecretValue::new("fixture-key"))
        .unwrap();
    let mut settings = default_antigravity_settings();
    settings.version = 3;
    settings.providers.push(provider);
    write_settings_file(&file, &settings).unwrap();
    let open = |dir| {
        Rig::open(
            dir,
            SettingsManager::from_file(file.clone()),
            VersionProber::default(),
            Arc::clone(&keyring),
        )
    };
    let mut rig = open(dir);
    assert_eq!(rig.capability_status(60)["image_generation"]["state"], "ambiguous");
    let pin = json!({"mode":"provider","provider":"coast","model":"studio-image"});
    let update = rig
        .person(
            61,
            json!({"op":"set-capabilities","capabilities":{"image_generation":pin}}),
        )
        .unwrap_or_else(|| rig.wait_for_peer_reply(61));
    assert_eq!(update["reply"], "capability-status", "{update}");
    let (thread, auth, session) = rig.start_thread("builtin-antigravity", "coast-sess");
    let spawns = rig.harness.spawns();
    let first = rig.dir.0.join("morning.png");
    let second = rig.dir.0.join("evening.png");
    let mut previous = None;
    for (prompt, path) in [("Coast at dawn", &first), ("Make it dusk", &second)] {
        let mut args = json!({"prompt":prompt, "output_path":path});
        let mut parts = vec![json!({"text":prompt})];
        if let Some(data) = previous {
            args["reference_images"] = json!([first]);
            parts.push(json!({"inlineData":{"mimeType":"image/png","data":data}}));
        }
        let outcome = rig.tool_outcome(
            62,
            json!({
                "op":"mcp-call", "tool":"generate_image", "session":session, "auth":auth, "arguments":args
            }),
        );
        let card = &outcome
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "request")
            .unwrap()
            .message;
        let detail = card["detail"].as_str().unwrap();
        assert!(detail.contains("Studio") && detail.contains("studio-image") && detail.contains(prompt));
        if path == &second {
            assert!(detail.contains(first.to_str().unwrap()));
        }
        let ok = rig
            .person(
                63,
                json!({"op":"answer","thread":thread,"request":card["request"],"answer":"once"}),
            )
            .unwrap();
        assert_eq!(ok["reply"], "ok");
        let png = sample_png(if path == &first { 22 } else { 24 }, 15);
        let encoded = STANDARD.encode(&png);
        previous = Some(encoded.clone());
        let server = listener.try_clone().unwrap();
        let response = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let (head, bytes) = read_http_request(&mut stream).unwrap();
            assert!(head.starts_with("POST /v1beta/models/studio-image:generateContent "));
            assert!(head.to_ascii_lowercase().contains("x-goog-api-key: fixture-key"));
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["contents"], json!([{"role":"user","parts":parts}]));
            write_json_response(
                &mut stream,
                200,
                &json!({"candidates":[{"content":{"parts":[
                    {"inlineData":{"mimeType":"image/png","data":encoded}}
                ]}}]}),
            );
        });
        let result = rig.wait_for_peer_reply(62);
        assert_eq!(result["ok"], true, "{result}");
        response.join().unwrap();
        assert_eq!(fs::read(path).unwrap(), png);
        assert_eq!(rig.harness.spawns(), spawns);
    }
    let Rig { dir, svc, .. } = rig;
    drop(svc);
    let mut restarted = open(dir);
    let status = restarted.capability_status(64);
    assert_eq!(status["image_generation"]["configured"], pin);
    assert_eq!(status["image_generation"]["providers"][0]["key_status"], "set");
    let saved = restarted
        .svc
        .handle_request(
            65,
            false,
            false,
            &json!({"op":"resume","thread":thread}),
            &mut restarted.log,
        )
        .reply
        .unwrap();
    let images: Vec<_> = saved["turns"][0]["acts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a.get("generated_image"))
        .collect();
    assert_eq!(images.len(), 2);
    for (image, width) in images.into_iter().zip([22, 24]) {
        assert_eq!(image["source"], json!({"provider":"Studio"}));
        assert_eq!(image["model"], "studio-image");
        assert_eq!(image["width"], width);
        assert!(!image["thumbnail_base64"].as_str().unwrap().is_empty());
    }
}

#[test]
fn malformed_output_symlink_escape_and_plan_mode_are_rejected_cleanly() {
    let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());

    let out_bad = rig.dir.0.join("bad.png");
    assert!(
        rig.person(
            80,
            json!({
                "op": "generate-image",
                "request_id": "bad-bytes",
                "prompt": "Not an image",
                "output_path": out_bad.to_string_lossy(),
            }),
        )
        .is_none()
    );
    let (run_name, staging_dir, output_dir, _) = rig.latest_image_run();
    rig.drive_image_run_to_prompt(&run_name, "sess-bad");
    fs::write(output_dir.join("generated.png"), b"definitely not png bytes").unwrap();
    rig.generated(&run_name);
    rig.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: run_name.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    assert!(rig.read_replies().is_empty());
    rig.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: run_name,
        result: Ok(()),
    });
    let reply = rig.wait_for_peer_reply(80);
    assert_eq!(reply["reply"], "error");
    assert!(!out_bad.exists());
    Rig::wait_for_staging_removed(&staging_dir);

    let real_ref = rig.dir.0.join("real.png");
    fs::write(&real_ref, sample_png(4, 4)).unwrap();
    let link_ref = rig.dir.0.join("link.png");
    symlink(&real_ref, &link_ref).unwrap();
    let spawns_before = rig.harness.spawns();
    assert!(
        rig.person(
            81,
            json!({
                "op": "generate-image",
                "prompt": "Use symlink",
                "reference_images": [link_ref.to_string_lossy()],
            }),
        )
        .is_none()
    );
    let err = rig.wait_for_peer_reply(81);
    assert_eq!(err["reply"], "error");
    assert_eq!(rig.harness.spawns(), spawns_before);

    let plan_send = rig
        .person(
            82,
            json!({
                "op": "send",
                "text": "Plan only",
                "instance": "claude-code",
                "mode": "plan",
                "cwd": rig.dir.0.to_string_lossy(),
            }),
        )
        .unwrap();
    assert_eq!(plan_send["reply"], "sent", "{plan_send}");
    let tid = plan_send["thread"].as_str().unwrap().to_string();
    rig.harness.push_event(HarnessEvent::Initialized);
    rig.read_replies();
    rig.harness.push_event(HarnessEvent::SessionReady {
        thread_id: tid.clone(),
        session_id: "claude-plan-sess".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    rig.read_replies();
    rig.harness.push_event(HarnessEvent::ModeSet {
        thread_id: tid.clone(),
        turn: Some(1),
    });
    rig.read_replies();
    let servers = rig.harness.mcp_servers_for(&tid);
    let auth = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == "CROWBAR_MCP_AUTH")
        .unwrap()
        .1
        .clone();
    let session = servers[0]
        .env
        .iter()
        .find(|(k, _)| k == "CROWBAR_MCP_SESSION")
        .unwrap()
        .1
        .clone();
    let spawns_before = rig.harness.spawns();
    let plan_refusal = rig
        .tool(
            83,
            json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session,
                "tool": "generate_image",
                "arguments": { "prompt": "Should be refused in plan mode" },
            }),
        )
        .unwrap();
    assert_eq!(plan_refusal["reply"], "mcp-result");
    assert_eq!(plan_refusal["ok"], false);
    assert!(
        plan_refusal["text"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("plan")
    );
    assert_eq!(rig.harness.spawns(), spawns_before);
}

#[test]
fn explicit_override_bypasses_same_harness_deferral_and_unverified_version_fails_closed() {
    {
        let mut settings = default_antigravity_settings();
        settings.instances.push(instance(
            "antigravity-work",
            HarnessKind::Antigravity,
            "Antigravity Work",
        ));
        settings.capabilities.image_generation = CapabilityTarget::Harness {
            instance: "builtin-antigravity".into(),
        };
        let mut rig = Rig::new(settings, VersionProber::default());
        let (tid, auth, session) = rig.start_thread("builtin-antigravity", "agy-main-sess");
        let out_path = rig.dir.0.join("override.png");
        let outcome = rig.tool_outcome(
            90,
            json!({
                "op": "mcp-call",
                "auth": auth,
                "session": session,
                "tool": "generate_image",
                "arguments": {
                    "prompt": "Route to work instance",
                    "backend": "harness",
                    "provider": "antigravity-work",
                    "output_path": out_path.to_string_lossy(),
                },
            }),
        );
        assert!(
            outcome.reply.is_none(),
            "override targeting another instance should prompt/spawn"
        );
        let card = &outcome
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "request")
            .unwrap()
            .message;
        let detail = card["detail"].as_str().unwrap();
        assert!(
            detail.contains("Harness    Antigravity Work (antigravity-work)"),
            "{detail}"
        );
        assert!(detail.contains("Capability    image-generator"), "{detail}");
        assert!(detail.contains("Model    gemini-4-neon"), "{detail}");
        let req_id = card["request"].as_str().unwrap();
        let approved = rig
            .person(93, json!({"op":"answer","thread":tid,"request":req_id,"answer":"once"}))
            .unwrap();
        assert_eq!(approved["reply"], "ok", "{approved}");
        let (run_name, staging_dir, output_dir, _) = rig.latest_image_run();
        rig.drive_image_run_to_prompt(&run_name, "ephem-work");
        let png = sample_png(6, 6);
        fs::write(output_dir.join("generated.png"), &png).unwrap();
        rig.generated(&run_name);
        rig.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: run_name.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        assert!(rig.read_replies().is_empty());
        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run_name,
            result: Ok(()),
        });
        let reply = rig.wait_for_peer_reply(90);
        assert_eq!(reply["ok"], true, "{reply}");
        let payload: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
        assert_eq!(payload["provider"], "antigravity-work");
        assert_eq!(payload["model"], "gemini-4-neon");
        Rig::wait_for_staging_removed(&staging_dir);
    }

    {
        let mut rig = Rig::new(default_antigravity_settings(), VersionProber::default());
        let bad_model = rig
            .person(
                94,
                json!({
                    "op": "generate-image",
                    "prompt": "Reject capability label as model",
                    "backend": "harness",
                    "provider": "builtin-antigravity",
                    "model": "image-generator",
                }),
            )
            .unwrap();
        assert_eq!(bad_model["reply"], "error", "{bad_model}");
        assert_eq!(bad_model["code"], "unsupported", "{bad_model}");
        assert_eq!(rig.harness.spawns(), 0);
    }

    for version in ["1.5.28", "1.6.0", "unknown"] {
        let mut rig = Rig::new(
            default_antigravity_settings(),
            VersionProber {
                antigravity_version: Some(version.into()),
            },
        );
        let status = rig.capability_status(91);
        assert_eq!(
            status["image_generation"]["state"], "unavailable",
            "version {version} must fail closed"
        );
        let err = rig
            .person(92, json!({ "op": "generate-image", "prompt": "Should fail closed" }))
            .unwrap();
        assert_eq!(err["reply"], "error", "version {version}: {err}");
        assert_eq!(rig.harness.spawns(), 0);
    }
}

#[test]
fn shared_provider_and_harness_id_requires_explicit_backend_and_mode_change_cancels_harness_run() {
    let mut settings = default_antigravity_settings();
    settings
        .instances
        .push(instance("shared", HarnessKind::Antigravity, "Shared Harness"));
    settings.providers.push(ProviderConfig {
        id: "shared".into(),
        kind: ProviderKind::OpenaiImages,
        name: "Shared Provider".into(),
        base_url: Some("http://127.0.0.1:1".into()),
        api_key_secret: None,
        default_model: Some("gpt-image-1".into()),
        models: Vec::new(),
        enabled: true,
        allow_insecure_http: false,
    });
    settings.capabilities.image_generation = CapabilityTarget::Harness {
        instance: "shared".into(),
    };
    let mut rig = Rig::new(settings, VersionProber::default());

    let ambiguous = rig
        .person(
            100,
            json!({
                "op": "generate-image",
                "prompt": "Ambiguous target",
                "provider": "shared",
            }),
        )
        .unwrap();
    assert_eq!(ambiguous["reply"], "error", "{ambiguous}");
    assert_eq!(ambiguous["code"], "refused", "{ambiguous}");
    assert!(ambiguous["message"].as_str().unwrap().contains("backend"));
    assert_eq!(rig.harness.spawns(), 0);

    let out_harness = rig.dir.0.join("shared-harness.png");
    assert!(
        rig.person(
            101,
            json!({
                "op": "generate-image",
                "request_id": "shared-call",
                "prompt": "Explicit harness target",
                "backend": "harness",
                "provider": "shared",
                "output_path": out_harness.to_string_lossy(),
            }),
        )
        .is_none()
    );
    let (run_name, staging_dir, output_dir, _) = rig.latest_image_run();
    rig.drive_image_run_to_prompt(&run_name, "sess-shared-harness");
    let duplicate = rig.person(110, json!({
        "op": "generate-image", "request_id":"shared-call", "prompt":"Another image", "backend":"provider", "provider":"shared"
    }));
    assert_eq!(duplicate.unwrap()["code"], "already-exists");
    let png = sample_png(6, 6);
    fs::write(output_dir.join("generated.png"), &png).unwrap();
    rig.generated(&run_name);
    rig.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: run_name.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    assert!(rig.read_replies().is_empty());
    rig.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: run_name,
        result: Ok(()),
    });
    let reply = rig.wait_for_peer_reply(101);
    assert_eq!(reply["reply"], "generated-image", "{reply}");
    assert_eq!(reply["provider"], "shared");
    assert_eq!(fs::read(&out_harness).unwrap(), png);
    Rig::wait_for_staging_removed(&staging_dir);

    let (_agy_tid, agy_auth, agy_session) = rig.start_thread("shared", "sess-agy-shared");
    let outcome = rig.tool_outcome(
        102,
        json!({
            "op": "mcp-call",
            "auth": agy_auth,
            "session": agy_session,
            "tool": "generate_image",
            "arguments": {
                "prompt": "Route to colliding provider id",
                "backend": "provider",
                "provider": "shared",
            },
        }),
    );
    assert!(outcome.reply.is_none());
    let card = &outcome
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap()
        .message;
    assert!(
        card["detail"]
            .as_str()
            .unwrap()
            .contains("Provider    Shared Provider (shared)"),
        "{card}"
    );

    let (oc_tid, oc_auth, oc_session) = rig.start_thread("opencode", "sess-oc-mode");
    let out_mode = rig.dir.0.join("mode-cancelled.png");
    assert!(
        rig.tool(
            103,
            json!({
                "op": "mcp-call",
                "auth": oc_auth,
                "session": oc_session,
                "tool": "generate_image",
                "arguments": {
                    "prompt": "Cancelled by mode change",
                    "output_path": out_mode.to_string_lossy(),
                },
            }),
        )
        .is_none()
    );
    let (run_name, staging_dir, output_dir, _) = rig.latest_image_run();
    rig.drive_image_run_to_prompt(&run_name, "sess-mode-cancel");
    rig.harness.push_event(HarnessEvent::AccessChanged {
        source: None,
        thread_id: oc_tid,
        session_id: Some("sess-oc-mode".into()),
        mode: "plan".into(),
        configured: "plan".into(),
    });
    let replies = rig.read_replies();
    assert!(
        replies
            .iter()
            .any(|(peer, msg)| *peer == 103 && msg["reply"] == "mcp-result" && msg["ok"] == false),
        "mode change must cancel in-flight harness image run: {replies:?}"
    );
    fs::write(output_dir.join("generated.png"), sample_png(6, 6)).unwrap();
    rig.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: run_name,
        result: Ok(()),
    });
    let _ = rig.read_replies();
    assert!(!out_mode.exists());
    Rig::wait_for_staging_removed(&staging_dir);
}
