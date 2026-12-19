mod generate_image;

use crate::common;

use base64::Engine as _;
use common::TempDir;
use common::fake_harness::FakeHarnessHandle;
use crowbar_lever::harness::HarnessCapabilities;
use crowbar_lever::keyring::{Keyring, KeyringError, KeyringStatus, MemoryKeyring, ProviderKey, SecretPresence};
use crowbar_lever::log::Log;
use crowbar_lever::probe::{InstanceProber, KeyringProbe, ProbeResult};
use crowbar_lever::service::{
    DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, Service, unix_now,
};
use crowbar_lever::settings::{LeverSettings, SettingsManager};
use crowbar_lever::store::Store;
use crowbar_protocol::lever::{
    CapabilityTarget, ClientRequest, HarnessInstanceConfig, InstanceState, ProviderConfig, ProviderKind, SecretValue,
};
use image::{ImageBuffer, ImageFormat, Rgb};
use serde_json::{Value, json};
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

struct QuietProber;

impl InstanceProber for QuietProber {
    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        ProbeResult {
            installed: true,
            state: if instance.enabled {
                InstanceState::Ready
            } else {
                InstanceState::Off
            },
            version: Some("1.0.0".into()),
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
            locked_detail: None,
            keyring_probed: true,
            local_signin: None,
        }
    }
}

struct SpyKeyring {
    inner: Arc<MemoryKeyring>,
    forbidden_thread: ThreadId,
    pause_gate: Mutex<Option<ServerGate>>,
    paused_reads: Mutex<Option<ServerGate>>,
    read_calls: AtomicUsize,
}

impl SpyKeyring {
    fn unlocked() -> Arc<Self> {
        Arc::new(Self {
            inner: MemoryKeyring::unlocked(),
            forbidden_thread: std::thread::current().id(),
            pause_gate: Mutex::new(None),
            paused_reads: Mutex::new(None),
            read_calls: AtomicUsize::new(0),
        })
    }

    fn set_locked(&self, locked: bool) {
        self.inner.set_locked(locked);
    }

    fn seed(&self, provider: &ProviderConfig, secret: &str) {
        let key = ProviderKey::for_provider(provider).expect("provider declares a secret name");
        self.inner.set_provider_secret(&key, &SecretValue::new(secret)).unwrap();
    }

    fn arm_status_pause(&self) -> ServerGate {
        let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        *self.pause_gate.lock().unwrap() = Some(Arc::clone(&gate));
        gate
    }

    fn clear_status_pause(&self) {
        *self.pause_gate.lock().unwrap() = None;
    }

    fn read_count(&self) -> usize {
        self.read_calls.load(Ordering::SeqCst)
    }

    fn assert_off_loop(&self, op: &str) {
        assert_ne!(
            std::thread::current().id(),
            self.forbidden_thread,
            "Keyring::{op} must never be called on the service event-loop thread"
        );
    }
}

impl Keyring for SpyKeyring {
    fn status(&self, instance_id: &str, names: &[String]) -> KeyringStatus {
        self.assert_off_loop("status");
        self.inner.status(instance_id, names)
    }

    fn read_env(&self, instance_id: &str, names: &[String]) -> Result<Vec<(String, SecretValue)>, KeyringError> {
        self.assert_off_loop("read_env");
        self.inner.read_env(instance_id, names)
    }

    fn set(&self, instance_id: &str, name: &str, value: &SecretValue) -> Result<(), KeyringError> {
        self.assert_off_loop("set");
        self.inner.set(instance_id, name, value)
    }

    fn remove(&self, instance_id: &str, name: &str) -> Result<(), KeyringError> {
        self.assert_off_loop("remove");
        self.inner.remove(instance_id, name)
    }

    fn remove_instance(&self, instance_id: &str) -> Result<(), KeyringError> {
        self.assert_off_loop("remove_instance");
        self.inner.remove_instance(instance_id)
    }

    fn provider_secret_status(&self, key: &ProviderKey) -> SecretPresence {
        self.assert_off_loop("provider_secret_status");
        let gate = self.pause_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            let (lock, cvar) = &*gate;
            let mut st = lock.lock().unwrap();
            st.0 = true;
            cvar.notify_all();
            while !st.1 {
                st = cvar.wait(st).unwrap();
            }
        }
        self.inner.provider_secret_status(key)
    }

    fn read_provider_secret(&self, key: &ProviderKey) -> Result<Option<SecretValue>, KeyringError> {
        self.assert_off_loop("read_provider_secret");
        self.read_calls.fetch_add(1, Ordering::SeqCst);
        let gate = self.paused_reads.lock().unwrap().clone();
        if let Some(gate) = gate {
            let (lock, cvar) = &*gate;
            let _guard = cvar
                .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(10), |s| !s.1)
                .unwrap();
        }
        self.inner.read_provider_secret(key)
    }

    fn set_provider_secret(&self, key: &ProviderKey, value: &SecretValue) -> Result<(), KeyringError> {
        self.assert_off_loop("set_provider_secret");
        self.inner.set_provider_secret(key, value)
    }

    fn remove_provider_secrets(&self, provider_id: &str) -> Result<(), KeyringError> {
        self.assert_off_loop("remove_provider_secrets");
        self.inner.remove_provider_secrets(provider_id)
    }
}

fn sample_png(w: u32, h: u32) -> Vec<u8> {
    let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(w, h, |x, y| Rgb([x as u8, y as u8, 200]));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

fn build_service(dir: &TempDir, settings: LeverSettings, keyring: Arc<dyn Keyring>) -> (Service, Log) {
    service_for_settings(dir, SettingsManager::in_memory(settings), keyring)
}

fn service_for_settings(dir: &TempDir, mgr: SettingsManager, keyring: Arc<dyn Keyring>) -> (Service, Log) {
    let store = Store::open(&dir.0.join("lever.db"), unix_now()).unwrap();
    let log = Log::open(dir.0.join("lever.log")).unwrap();
    let harness = FakeHarnessHandle::new(HarnessCapabilities::default());
    let service = Service::with_settings(
        store,
        mgr,
        Box::new(harness.factory()),
        Box::new(QuietProber),
        keyring,
        None,
        dir.0.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    (service, log)
}

fn ask_capability_status(service: &mut Service, log: &mut Log, peer_id: u64) -> Value {
    let out = service.handle_request(peer_id, true, false, &json!({ "op": "capability-status" }), log);
    if let Some(reply) = out.reply {
        return reply;
    }
    wait_for_peer_reply(service, log, peer_id)
}

fn read_http_head(stream: &mut TcpStream) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 2048];
    let header_end = loop {
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let content_len = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let mut have = raw.len().saturating_sub(header_end);
    while have < content_len {
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        have += n;
    }
}

fn write_json_response(stream: &mut TcpStream, status: u16, body: &Value) {
    let bytes = serde_json::to_vec(body).unwrap();
    let header = format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(&bytes);
    let _ = stream.flush();
}

fn wait_for_peer_reply(service: &mut Service, log: &mut Log, peer_id: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        for reply in service.take_peer_replies() {
            if reply.peer_id == peer_id {
                return reply.message;
            }
        }
        let probe_effects = service.on_probe_ready(log);
        for reply in probe_effects.replies {
            if reply.peer_id == peer_id {
                return reply.message;
            }
        }
        let effects = service.on_wake(log);
        for reply in effects.replies {
            if reply.peer_id == peer_id {
                return reply.message;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for deferred reply to peer {peer_id}");
}

type ServerGate = Arc<(Mutex<(bool, bool)>, Condvar)>;

fn slow_fixture_server(png: Vec<u8>) -> (String, ServerGate, std::thread::JoinHandle<()>) {
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let gate_srv = Arc::clone(&gate);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_http_head(&mut stream);
        let (lock, cvar) = &*gate_srv;
        let mut st = lock.lock().unwrap();
        st.0 = true;
        cvar.notify_all();
        while !st.1 {
            st = cvar.wait(st).unwrap();
        }
        drop(st);
        write_json_response(&mut stream, 200, &json!({ "data": [{ "b64_json": b64 }] }));
    });
    (format!("http://127.0.0.1:{port}"), gate, handle)
}

#[test]
fn non_blocking_generate_image_explicit_cancel_and_status_keep_loop_responsive() {
    let dir = TempDir::new();
    let png = sample_png(24, 24);
    let (base_url, gate, server) = slow_fixture_server(png);

    let keyring = SpyKeyring::unlocked();
    let provider = ProviderConfig {
        id: "openai-local".into(),
        kind: ProviderKind::OpenaiImages,
        name: "Local OpenAI".into(),
        base_url: Some(base_url),
        api_key_secret: Some("OPENAI_API_KEY".into()),
        default_model: Some("gpt-image-1".into()),
        models: vec!["gpt-image-1".into()],
        enabled: true,
        allow_insecure_http: false,
    };
    keyring.seed(&provider, "sk-never-in-status");
    let mut settings = LeverSettings::default();
    settings.providers.push(provider);

    let (mut service, mut log) = build_service(&dir, settings, Arc::clone(&keyring) as Arc<dyn Keyring>);

    let status_reply = ask_capability_status(&mut service, &mut log, 1);
    assert_eq!(status_reply["reply"], "capability-status");
    assert_eq!(status_reply["image_generation"]["state"], "ready");
    assert!(!status_reply.to_string().contains("sk-never-in-status"));
    assert_eq!(keyring.read_count(), 0, "status must never read secret values");

    let out_path = dir.0.join("cancelled-explicit.png");
    let outcome = service.handle_request(
        10,
        true,
        false,
        &json!({
            "op": "generate-image",
            "request_id": "cap-slow-1",
            "prompt": "A calm lake",
            "output_path": out_path.to_string_lossy(),
        }),
        &mut log,
    );
    assert!(outcome.reply.is_none(), "generate-image must run off the event loop");

    let (lock, cvar) = &*gate;
    let mut st = lock.lock().unwrap();
    while !st.0 {
        st = cvar.wait(st).unwrap();
    }
    drop(st);
    assert_eq!(keyring.read_count(), 1, "worker reads secret once off the event loop");

    let ping = service
        .handle_request(11, true, false, &json!({ "op": "status" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(ping["reply"], "status");

    let cancel_reply = service
        .handle_request(
            12,
            true,
            false,
            &json!({ "op": "cancel-capability", "request_id": "cap-slow-1" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(cancel_reply["reply"], "ok");

    let cancelled_peer_reply = wait_for_peer_reply(&mut service, &mut log, 10);
    assert_eq!(cancelled_peer_reply["reply"], "error");
    assert_eq!(cancelled_peer_reply["code"], "cancelled");

    let mut st = lock.lock().unwrap();
    st.1 = true;
    cvar.notify_all();
    drop(st);
    server.join().unwrap();

    let _ = service.on_wake(&mut log);
    assert!(!out_path.exists());
    assert!(!dir.0.join("generated-images").exists());
}

#[test]
fn in_progress_keyring_refresh_holds_generate_image_and_never_substitutes_another_provider() {
    let dir = TempDir::new();
    let local_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    local_listener.set_nonblocking(true).unwrap();
    let local_port = local_listener.local_addr().unwrap().port();

    let keyring = SpyKeyring::unlocked();
    let openai = ProviderConfig {
        id: "openai".into(),
        kind: ProviderKind::OpenaiImages,
        name: "OpenAI".into(),
        base_url: Some("http://127.0.0.1:1".into()),
        api_key_secret: Some("API_KEY".into()),
        default_model: Some("gpt-image-1".into()),
        models: Vec::new(),
        enabled: true,
        allow_insecure_http: false,
    };
    keyring.seed(&openai, "sk-openai-refresh-test");
    let local = ProviderConfig {
        id: "local".into(),
        kind: ProviderKind::OpenaiImages,
        name: "Local".into(),
        base_url: Some(format!("http://127.0.0.1:{local_port}")),
        api_key_secret: None,
        default_model: Some("flux".into()),
        models: Vec::new(),
        enabled: true,
        allow_insecure_http: false,
    };

    let gate = keyring.arm_status_pause();
    let mut settings = LeverSettings::default();
    settings.providers.push(openai);
    settings.providers.push(local);
    settings.capabilities.image_generation = CapabilityTarget::Auto;

    let (mut service, mut log) = build_service(&dir, settings, Arc::clone(&keyring) as Arc<dyn Keyring>);

    let (lock, cvar) = &*gate;
    let mut st = lock.lock().unwrap();
    while !st.0 {
        st = cvar.wait(st).unwrap();
    }
    drop(st);

    let status_out = service.handle_request(100, true, false, &json!({ "op": "capability-status" }), &mut log);
    assert!(status_out.reply.is_none());

    let gen_out = service.handle_request(
        101,
        true,
        false,
        &json!({
            "op": "generate-image",
            "request_id": "held-auto",
            "prompt": "Must not pick local while openai status refreshes"
        }),
        &mut log,
    );
    assert!(gen_out.reply.is_none(), "generate-image must wait for refresh");

    let cancelled_held = service.handle_request(
        102,
        true,
        false,
        &json!({
            "op": "generate-image",
            "request_id": "held-cancel",
            "prompt": "Cancel me while held"
        }),
        &mut log,
    );
    assert!(cancelled_held.reply.is_none());
    let cancel_ok = service
        .handle_request(
            103,
            true,
            false,
            &json!({ "op": "cancel-capability", "request_id": "held-cancel" }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(cancel_ok["reply"], "ok");
    let cancelled_reply = wait_for_peer_reply(&mut service, &mut log, 102);
    assert_eq!(cancelled_reply["code"], "cancelled");

    let ping = service
        .handle_request(104, true, false, &json!({ "op": "status" }), &mut log)
        .reply
        .unwrap();
    assert_eq!(ping["reply"], "status");
    assert!(
        local_listener.accept().is_err(),
        "local provider must never be contacted while openai key status is refreshing"
    );

    keyring.clear_status_pause();
    let mut st = lock.lock().unwrap();
    st.1 = true;
    cvar.notify_all();
    drop(st);

    let mut got_status = None;
    let mut got_gen = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while (got_status.is_none() || got_gen.is_none()) && Instant::now() < deadline {
        for reply in service.on_probe_ready(&mut log).replies {
            if reply.peer_id == 100 {
                got_status = Some(reply.message);
            } else if reply.peer_id == 101 {
                got_gen = Some(reply.message);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let status_reply = got_status.expect("capability-status reply");
    let gen_reply = got_gen.expect("deferred generate-image reply");
    assert_eq!(status_reply["image_generation"]["state"], "ambiguous");
    assert_eq!(gen_reply["reply"], "error");
    assert_eq!(gen_reply["code"], "refused");
    assert!(gen_reply["message"].as_str().unwrap_or("").contains("Choose one"));
    assert!(
        local_listener.accept().is_err(),
        "local provider must still never be contacted after refresh settles as ambiguous"
    );
    assert_eq!(keyring.read_count(), 0);
}

#[test]
fn held_generate_image_proceeds_after_single_provider_refresh_and_worker_fails_if_locked_after_status() {
    let dir = TempDir::new();
    let (url, _bodies, srv) = spawn_recording_openai_fixture(sample_png(16, 16));

    let keyring = SpyKeyring::unlocked();
    let openai = ProviderConfig {
        id: "openai".into(),
        kind: ProviderKind::OpenaiImages,
        name: "OpenAI".into(),
        base_url: Some(url),
        api_key_secret: Some("API_KEY".into()),
        default_model: Some("gpt-image-1".into()),
        models: Vec::new(),
        enabled: true,
        allow_insecure_http: false,
    };
    keyring.seed(&openai, "sk-openai-single");

    let gate = keyring.arm_status_pause();
    let mut settings = LeverSettings::default();
    settings.providers.push(openai);

    let (mut service, mut log) = build_service(&dir, settings, Arc::clone(&keyring) as Arc<dyn Keyring>);

    let (lock, cvar) = &*gate;
    let mut st = lock.lock().unwrap();
    while !st.0 {
        st = cvar.wait(st).unwrap();
    }
    drop(st);

    let out = service.handle_request(
        110,
        true,
        false,
        &json!({
            "op": "generate-image",
            "request_id": "held-single",
            "prompt": "Run after initial probe finishes"
        }),
        &mut log,
    );
    assert!(out.reply.is_none());

    keyring.clear_status_pause();
    let mut st = lock.lock().unwrap();
    st.1 = true;
    cvar.notify_all();
    drop(st);

    let reply = wait_for_peer_reply(&mut service, &mut log, 110);
    srv.join().unwrap();
    assert_eq!(reply["reply"], "generated-image");
    assert_eq!(reply["provider"], "openai");
    assert_eq!(keyring.read_count(), 1);

    keyring.set_locked(true);
    let locked_on_worker = service.handle_request(
        111,
        true,
        false,
        &json!({
            "op": "generate-image",
            "request_id": "locked-at-worker",
            "prompt": "Keyring locked after cached status settled"
        }),
        &mut log,
    );
    assert!(locked_on_worker.reply.is_none());
    let worker_reply = wait_for_peer_reply(&mut service, &mut log, 111);
    assert_eq!(worker_reply["reply"], "error");
    assert_eq!(worker_reply["code"], "locked");
}

#[test]
fn peer_disconnect_and_stop_all_abort_workers_and_prevent_late_writes() {
    for use_stop_all in [false, true] {
        let dir = TempDir::new();
        let png = sample_png(20, 20);
        let (base_url, gate, server) = slow_fixture_server(png);

        let mut settings = LeverSettings::default();
        settings.providers.push(ProviderConfig {
            id: "local".into(),
            kind: ProviderKind::OpenaiImages,
            name: "Local".into(),
            base_url: Some(base_url),
            api_key_secret: None,
            default_model: Some("gpt-image-1".into()),
            models: Vec::new(),
            enabled: true,
            allow_insecure_http: false,
        });

        let (mut service, mut log) = build_service(&dir, settings, SpyKeyring::unlocked());
        let out_path = dir.0.join("must-not-write.png");

        let outcome = service.handle_request(
            20,
            true,
            false,
            &json!({
                "op": "generate-image",
                "request_id": "cap-disc",
                "prompt": "A starry night",
                "output_path": out_path.to_string_lossy(),
            }),
            &mut log,
        );
        assert!(outcome.reply.is_none());

        let (lock, cvar) = &*gate;
        let mut st = lock.lock().unwrap();
        while !st.0 {
            st = cvar.wait(st).unwrap();
        }
        drop(st);

        if use_stop_all {
            let stop_reply = service
                .handle_request(21, true, false, &json!({ "op": "stop-all" }), &mut log)
                .reply
                .unwrap();
            assert_eq!(stop_reply["reply"], "ok");
            let peer_reply = wait_for_peer_reply(&mut service, &mut log, 20);
            assert_eq!(peer_reply["reply"], "error");
            assert_eq!(peer_reply["code"], "cancelled");
        } else {
            service.on_peer_gone(20);
        }

        let mut st = lock.lock().unwrap();
        st.1 = true;
        cvar.notify_all();
        drop(st);
        server.join().unwrap();

        let _ = service.on_wake(&mut log);
        assert!(!out_path.exists());
    }
}

#[test]
fn failing_selected_provider_returns_error_with_zero_fallback_to_second_provider() {
    let dir = TempDir::new();
    let failing_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let failing_port = failing_listener.local_addr().unwrap().port();
    let failing_srv = std::thread::spawn(move || {
        let (mut stream, _) = failing_listener.accept().unwrap();
        read_http_head(&mut stream);
        write_json_response(
            &mut stream,
            500,
            &json!({ "error": { "message": "upstream failure on primary" } }),
        );
    });

    let backup_hits = Arc::new(AtomicUsize::new(0));
    let backup_hits_srv = Arc::clone(&backup_hits);
    let backup_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    backup_listener.set_nonblocking(true).unwrap();
    let backup_port = backup_listener.local_addr().unwrap().port();

    let mut settings = LeverSettings::default();
    settings.providers.push(ProviderConfig {
        id: "primary".into(),
        kind: ProviderKind::OpenaiImages,
        name: "Primary".into(),
        base_url: Some(format!("http://127.0.0.1:{failing_port}")),
        api_key_secret: None,
        default_model: Some("gpt-image-1".into()),
        models: Vec::new(),
        enabled: true,
        allow_insecure_http: false,
    });
    settings.providers.push(ProviderConfig {
        id: "backup".into(),
        kind: ProviderKind::GoogleGemini,
        name: "Backup".into(),
        base_url: Some(format!("http://127.0.0.1:{backup_port}")),
        api_key_secret: None,
        default_model: Some("gemini-2.5-flash-image".into()),
        models: Vec::new(),
        enabled: true,
        allow_insecure_http: false,
    });
    settings.capabilities.image_generation = CapabilityTarget::Provider {
        provider: "primary".into(),
        model: None,
    };

    let (mut service, mut log) = build_service(&dir, settings, SpyKeyring::unlocked());
    let req = serde_json::to_value(ClientRequest::GenerateImage(
        crowbar_protocol::lever::GenerateImageRequest {
            request_id: Some("no-fallback".into()),
            prompt: "Test prompt".into(),
            reference_images: Vec::new(),
            aspect_ratio: None,
            size: None,
            output_path: None,
            backend: None,
            provider: None,
            expected_provider: None,
            model: None,
        },
    ))
    .unwrap();
    let outcome = service.handle_request(30, true, false, &req, &mut log);
    assert!(outcome.reply.is_none());

    let reply = wait_for_peer_reply(&mut service, &mut log, 30);
    failing_srv.join().unwrap();

    if backup_listener.accept().is_ok() {
        backup_hits_srv.fetch_add(1, Ordering::SeqCst);
    }

    assert_eq!(reply["reply"], "error");
    let reason = reply["message"].as_str().unwrap();
    assert!(reason.contains("HTTP 500"));
    assert!(!reason.contains("upstream failure on primary"));
    assert_eq!(backup_hits.load(Ordering::SeqCst), 0);
    assert!(!PathBuf::from(&dir.0).join("generated-images").exists());
}

fn spawn_recording_openai_fixture(png: Vec<u8>) -> (String, Arc<Mutex<Vec<Value>>>, std::thread::JoinHandle<()>) {
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let bodies_srv = Arc::clone(&bodies);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                return;
            }
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..header_end]);
        let content_len = head
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body = raw[header_end..].to_vec();
        while body.len() < content_len {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
        }
        body.truncate(content_len);
        if let Ok(parsed) = serde_json::from_slice::<Value>(&body) {
            bodies_srv.lock().unwrap().push(parsed);
        }
        write_json_response(&mut stream, 200, &json!({ "data": [{ "b64_json": b64 }] }));
    });
    (format!("http://127.0.0.1:{port}"), bodies, handle)
}

fn single_provider_service(dir: &TempDir, base_url: String, keys: Arc<SpyKeyring>) -> (Service, Log) {
    let provider = ProviderConfig {
        id: "images".into(),
        kind: ProviderKind::OpenaiImages,
        name: "Images".into(),
        base_url: Some(base_url),
        api_key_secret: Some("API_KEY".into()),
        default_model: Some("gpt-image-1".into()),
        models: vec![],
        enabled: true,
        allow_insecure_http: false,
    };
    keys.seed(&provider, "synthetic");
    let mut settings = LeverSettings::default();
    settings.providers.push(provider);
    let (mut service, mut log) = build_service(dir, settings, keys);
    let status = ask_capability_status(&mut service, &mut log, 1);
    assert_eq!(status["image_generation"]["state"], "ready");
    (service, log)
}

#[test]
fn cancellation_after_publication_cannot_report_that_the_image_was_discarded() {
    let dir = TempDir::new();
    let (url, _, server) = spawn_recording_openai_fixture(sample_png(12, 12));
    let (mut service, mut log) = single_provider_service(&dir, url, SpyKeyring::unlocked());
    let path = dir.0.join("saved.png");
    let request = json!({
        "op": "generate-image", "prompt": "A lake", "request_id": "published", "output_path": path,
    });
    assert!(
        service
            .handle_request(2, true, false, &request, &mut log)
            .reply
            .is_none()
    );
    server.join().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(path.exists());
    let cancel = json!({"op":"cancel-capability", "request_id":"published"});
    let result = service.handle_request(3, true, false, &cancel, &mut log).reply.unwrap();
    assert_eq!(result["code"], "no-request");
    let saved = wait_for_peer_reply(&mut service, &mut log, 2);
    assert_eq!(saved["reply"], "generated-image");
    assert_eq!(saved["path"], json!(path));
}

#[test]
fn cancellation_bounds_live_workers_even_while_the_keyring_is_blocked() {
    let dir = TempDir::new();
    let keys = SpyKeyring::unlocked();
    let (mut service, mut log) = single_provider_service(&dir, "http://127.0.0.1:1".into(), keys.clone());
    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    *keys.paused_reads.lock().unwrap() = Some(gate.clone());
    let start = json!({"op":"generate-image", "prompt":"A river", "request_id":"slow-key"});
    let cancel = json!({"op":"cancel-capability", "request_id":"slow-key"});
    for count in 1..=4 {
        assert!(service.handle_request(2, true, false, &start, &mut log).reply.is_none());
        let deadline = Instant::now() + Duration::from_secs(2);
        while keys.read_count() < count && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(keys.read_count(), count);
        assert_eq!(
            service.handle_request(3, true, false, &cancel, &mut log).reply.unwrap()["reply"],
            "ok"
        );
        assert_eq!(wait_for_peer_reply(&mut service, &mut log, 2)["code"], "cancelled");
    }
    let fifth = service.handle_request(2, true, false, &start, &mut log);
    let (lock, cvar) = &*gate;
    lock.lock().unwrap().1 = true;
    cvar.notify_all();
    assert_eq!(fifth.reply.unwrap()["code"], "refused");
    assert_eq!(keys.read_count(), 4);
}

#[test]
fn overrides_including_model_only_resolve_strictly_with_no_auto_or_pinned_fallback() {
    let dir = TempDir::new();
    let (p1_url, p1_bodies, p1_srv) = spawn_recording_openai_fixture(sample_png(16, 16));
    let (p2_url, p2_bodies, p2_srv) = spawn_recording_openai_fixture(sample_png(16, 16));

    let p1 = ProviderConfig {
        id: "p1".into(),
        kind: ProviderKind::OpenaiImages,
        name: "Primary".into(),
        base_url: Some(p1_url),
        api_key_secret: Some("OPENAI_API_KEY".into()),
        default_model: Some("gpt-image-1".into()),
        models: vec!["gpt-image-1".into(), "dall-e-3".into()],
        enabled: true,
        allow_insecure_http: false,
    };
    let p2 = ProviderConfig {
        id: "p2".into(),
        kind: ProviderKind::OpenaiImages,
        name: "Secondary".into(),
        base_url: Some(p2_url),
        api_key_secret: Some("OPENAI_API_KEY".into()),
        default_model: Some("gpt-image-1".into()),
        models: vec!["gpt-image-1".into()],
        enabled: true,
        allow_insecure_http: false,
    };

    let keyring = SpyKeyring::unlocked();
    keyring.seed(&p1, "sk-p1-secret");
    keyring.seed(&p2, "sk-p2-secret");

    let mut settings = LeverSettings::default();
    settings.providers.push(p1);
    settings.capabilities.image_generation = CapabilityTarget::Provider {
        provider: "p1".into(),
        model: Some("gpt-image-1".into()),
    };

    let (mut service, mut log) = build_service(&dir, settings.clone(), Arc::clone(&keyring) as Arc<dyn Keyring>);
    let status = ask_capability_status(&mut service, &mut log, 39);
    let mut stale = status["image_generation"]["providers"][0].clone();
    stale["base_url"] = json!("https://images.example.org");
    let stale_result = service.handle_request(
        42,
        true,
        false,
        &json!({
            "op":"generate-image", "prompt":"A sunrise", "provider":"p1",
            "expected_provider":stale,
        }),
        &mut log,
    );
    assert_eq!(stale_result.reply.unwrap()["code"], "refused");
    assert_eq!(keyring.read_calls.load(Ordering::SeqCst), 0);

    let model_only = service.handle_request(
        40,
        true,
        false,
        &json!({
            "op": "generate-image",
            "request_id": "model-only-1",
            "prompt": "A sunrise",
            "model": "dall-e-3"
        }),
        &mut log,
    );
    assert!(model_only.reply.is_none());
    let reply = wait_for_peer_reply(&mut service, &mut log, 40);
    p1_srv.join().unwrap();
    assert_eq!(reply["reply"], "generated-image");
    assert_eq!(reply["provider"], "p1");
    assert_eq!(reply["model"], "dall-e-3");
    assert_eq!(p1_bodies.lock().unwrap()[0]["model"], "dall-e-3");

    let missing_override = service
        .handle_request(
            41,
            true,
            false,
            &json!({
                "op": "generate-image",
                "prompt": "A sunrise",
                "provider": "does-not-exist"
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(missing_override["reply"], "error");
    assert_eq!(missing_override["code"], "no-instance");

    keyring.set_locked(true);
    let locked_status = ask_capability_status(&mut service, &mut log, 410);
    assert_eq!(
        locked_status["image_generation"]["providers"][0]["key_status"],
        "locked"
    );
    let locked_reply = service
        .handle_request(
            42,
            true,
            false,
            &json!({
                "op": "generate-image",
                "prompt": "A sunrise"
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(locked_reply["reply"], "error");
    assert_eq!(locked_reply["code"], "locked");
    keyring.set_locked(false);

    settings.providers.push(p2);
    settings.capabilities.image_generation = CapabilityTarget::Auto;

    let (mut svc2, mut log2) = build_service(&dir, settings.clone(), Arc::clone(&keyring) as Arc<dyn Keyring>);
    let _ = ask_capability_status(&mut svc2, &mut log2, 429);
    let ambiguous_model_only = svc2
        .handle_request(
            43,
            true,
            false,
            &json!({
                "op": "generate-image",
                "prompt": "A sunrise",
                "model": "dall-e-3"
            }),
            &mut log2,
        )
        .reply
        .unwrap();
    assert_eq!(ambiguous_model_only["reply"], "error");
    assert_eq!(ambiguous_model_only["code"], "refused");

    let explicit_p2 = svc2.handle_request(
        44,
        true,
        false,
        &json!({
            "op": "generate-image",
            "request_id": "explicit-p2",
            "prompt": "A moon",
            "provider": "p2",
            "model": "gpt-image-1"
        }),
        &mut log2,
    );
    assert!(explicit_p2.reply.is_none());
    let reply2 = wait_for_peer_reply(&mut svc2, &mut log2, 44);
    p2_srv.join().unwrap();
    assert_eq!(reply2["reply"], "generated-image");
    assert_eq!(reply2["provider"], "p2");
    assert_eq!(p2_bodies.lock().unwrap()[0]["model"], "gpt-image-1");

    settings.capabilities.image_generation = CapabilityTarget::Off;
    let (mut svc3, mut log3) = build_service(&dir, settings, Arc::clone(&keyring) as Arc<dyn Keyring>);
    let _ = ask_capability_status(&mut svc3, &mut log3, 449);
    let off_reply = svc3
        .handle_request(
            45,
            true,
            false,
            &json!({
                "op": "generate-image",
                "prompt": "A moon",
                "provider": "p2"
            }),
            &mut log3,
        )
        .reply
        .unwrap();
    assert_eq!(off_reply["reply"], "error");
    assert_eq!(off_reply["code"], "refused");

    let thread_refused = svc3
        .handle_thread_request(
            46,
            true,
            "t-thread",
            &json!({
                "op": "generate-image",
                "prompt": "A moon"
            }),
            &mut log3,
        )
        .reply
        .unwrap();
    assert_eq!(thread_refused["reply"], "error");
    assert_eq!(thread_refused["code"], "unauthorized");
}

#[test]
fn no_key_custom_provider_runs_under_locked_keyring_and_harness_pin_never_substitutes_provider() {
    let dir = TempDir::new();
    let (url, _bodies, srv) = spawn_recording_openai_fixture(sample_png(16, 16));

    let mut settings = LeverSettings::default();
    settings.providers.push(ProviderConfig {
        id: "local-nokey".into(),
        kind: ProviderKind::OpenaiImages,
        name: "Local No Key".into(),
        base_url: Some(url),
        api_key_secret: None,
        default_model: Some("flux-local".into()),
        models: Vec::new(),
        enabled: true,
        allow_insecure_http: false,
    });

    let locked = crowbar_lever::keyring::LockedKeyring;
    let (mut service, mut log) = build_service(&dir, settings.clone(), Arc::new(locked));
    let outcome = service.handle_request(
        50,
        true,
        false,
        &json!({
            "op": "generate-image",
            "request_id": "nokey-locked",
            "prompt": "A cabin"
        }),
        &mut log,
    );
    assert!(outcome.reply.is_none());
    let reply = wait_for_peer_reply(&mut service, &mut log, 50);
    srv.join().unwrap();
    assert_eq!(reply["reply"], "generated-image");
    assert_eq!(reply["provider"], "local-nokey");

    if let Some(inst) = settings
        .instances
        .iter_mut()
        .find(|i| i.kind == crowbar_protocol::lever::HarnessKind::Antigravity)
    {
        inst.enabled = true;
        settings.capabilities.image_generation = CapabilityTarget::Harness {
            instance: inst.id.clone(),
        };
        let (mut svc2, mut log2) = build_service(&dir, settings, SpyKeyring::unlocked());
        let reply = svc2
            .handle_request(
                51,
                true,
                false,
                &json!({
                    "op": "generate-image",
                    "prompt": "Should not substitute provider"
                }),
                &mut log2,
            )
            .reply
            .unwrap();
        assert_eq!(reply["reply"], "error");
        assert_eq!(reply["code"], "refused");
    }
}

#[test]
fn a_settings_edit_awaiting_reload_prevents_generation_on_the_old_destination() {
    let dir = TempDir::new();
    let path = dir.0.join("lever.json");
    let mut settings = LeverSettings::default();
    let address = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let provider = ProviderConfig {
        id: "art".into(),
        kind: ProviderKind::OpenaiImages,
        name: "Art".into(),
        base_url: Some(format!("http://{address}")),
        api_key_secret: Some("API_KEY".into()),
        default_model: None,
        models: vec![],
        enabled: true,
        allow_insecure_http: false,
    };
    let keyring = SpyKeyring::unlocked();
    keyring.seed(&provider, "fixture-only");
    settings.providers.push(provider);
    let mut manager = SettingsManager::from_file(path.clone());
    manager.save(settings).unwrap();
    let (mut service, mut log) = service_for_settings(&dir, manager, keyring.clone());
    assert_eq!(
        ask_capability_status(&mut service, &mut log, 11)["image_generation"]["state"],
        "ready"
    );
    std::fs::write(&path, b"unfinished edit").unwrap();
    let result = service.handle_request(
        12,
        true,
        false,
        &json!({"op":"generate-image", "prompt":"test"}),
        &mut log,
    );
    let reply = result
        .reply
        .unwrap_or_else(|| wait_for_peer_reply(&mut service, &mut log, 12));
    assert_eq!(reply["code"], "refused", "{reply}");
    assert_eq!(keyring.read_calls.load(Ordering::SeqCst), 0);
    assert!(!dir.0.join("generated-images").exists());
}

#[test]
fn invalid_gemini_model_stops_before_reading_a_reference_or_key() {
    let dir = TempDir::new();
    let mut settings = LeverSettings::default();
    let provider = ProviderConfig {
        id: "paint".into(),
        name: "Paint".into(),
        kind: ProviderKind::GoogleGemini,
        base_url: Some("http://127.0.0.1:1".into()),
        api_key_secret: Some("API_KEY".into()),
        default_model: None,
        models: Vec::new(),
        enabled: true,
        allow_insecure_http: false,
    };
    let keys = SpyKeyring::unlocked();
    keys.seed(&provider, "fixture-only");
    settings.providers.push(provider);
    let (mut service, mut log) = build_service(&dir, settings, keys.clone());
    assert_eq!(
        ask_capability_status(&mut service, &mut log, 1)["image_generation"]["state"],
        "ready"
    );
    for model in ["org/model", "models/", "a b", "models/.."] {
        let req =
            json!({"op":"generate-image","model":model,"prompt":"Lake","reference_images":[dir.0.join("missing.png")]});
        let result = service.handle_request(2, true, false, &req, &mut log);
        let error = result.reply.expect("invalid Model rejected before worker submission");
        assert_eq!(error["code"], "invalid-request", "{error}");
        assert!(error["message"].as_str().unwrap().contains("Gemini Model"));
    }
    assert_eq!(keys.read_count(), 0);
}
