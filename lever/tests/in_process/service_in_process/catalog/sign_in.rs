use super::*;
use crowbar_lever::keyring::{Keyring, KeyringError, MemoryKeyring};
use crowbar_lever::probe::SystemInstanceProber;
use serde_json::Value;
use std::os::fd::RawFd;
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
        Self::on_desktop(answer, MemoryKeyring::unlocked(), None, change)
    }

    fn on_desktop(
        answer: &str,
        keyring: Arc<MemoryKeyring>,
        fulcrum: Option<PathBuf>,
        change: impl FnOnce(&mut HarnessInstanceConfig, &TempDir),
    ) -> Self {
        let dir = TempDir::new();
        let program = dir.0.join("agy");
        std::fs::write(
            &program,
            "#!/bin/sh\ncase \"$*\" in\n--version) [ ! -e \"$0.wait\" ] || { touch \"$0.waiting\"; while [ -e \"$0.wait\" ]; do sleep 0.01; done; }; cat \"$0.version\" ;;\n'login --status') echo asked >> \"$0.calls\"; . \"$0.answer\" ;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.0.join("agy.answer"), answer).unwrap();
        std::fs::write(dir.0.join("agy.version"), "1.5.30").unwrap();
        let mut instance: HarnessInstanceConfig = serde_json::from_value(json!({
            "id": ID, "kind": "antigravity", "name": "Antigravity", "program": program,
        }))
        .unwrap();
        change(&mut instance, &dir);
        let settings = LeverSettings {
            instances: vec![instance],
            ..Default::default()
        };
        Self::start(dir, settings, keyring, fulcrum)
    }

    fn start(dir: TempDir, settings: LeverSettings, keyring: Arc<MemoryKeyring>, fulcrum: Option<PathBuf>) -> Self {
        let (svc, handle, log) = with_prober_and_fulcrum(
            &dir,
            SettingsManager::in_memory(settings),
            Box::new(SystemInstanceProber::new(Arc::clone(&keyring) as Arc<dyn Keyring>)),
            Arc::clone(&keyring) as Arc<dyn Keyring>,
            fulcrum,
        );
        Self {
            dir,
            svc,
            handle,
            log,
            keyring,
        }
    }

    fn restarted(self) -> Self {
        let settings = self.svc.settings_snapshot().clone();
        let Self { dir, svc, keyring, .. } = self;
        drop(svc);
        Self::start(dir, settings, keyring, None)
    }

    fn answer(&self, answer: &str) {
        std::fs::write(self.dir.0.join("agy.answer"), answer).unwrap();
    }

    fn times_asked(&self) -> usize {
        self.account_calls("agy")
    }

    fn account_calls(&self, program: &str) -> usize {
        std::fs::read_to_string(self.dir.0.join(format!("{program}.calls")))
            .unwrap_or_default()
            .lines()
            .count()
    }

    fn ask(&mut self, request: &Value) -> Value {
        self.request(true, request)
    }

    fn call(&mut self, thread: &str, tool: &str, arguments: &Value) -> Value {
        let (auth, _) = mcp_credentials(&self.handle, thread);
        self.request(
            false,
            &json!({
                "op": "mcp-call", "auth": auth, "meta_session": "main", "tool": tool, "arguments": arguments,
            }),
        )
    }

    fn request(&mut self, person: bool, request: &Value) -> Value {
        let outcome = self.svc.handle_request(5, person, !person, request, &mut self.log);
        if let Some(reply) = outcome.reply {
            return reply;
        }
        self.wait_for_reply(5)
    }

    fn wait_for_reply(&mut self, peer: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let mut replies = self.svc.on_probe_ready(&mut self.log).replies;
            replies.extend(self.svc.on_wake(&mut self.log).replies);
            if let Some(reply) = replies.into_iter().find(|reply| reply.peer_id == peer) {
                return reply.message;
            }
            assert!(Instant::now() < deadline, "no reply to peer {peer}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn check(&mut self) -> Value {
        let snapshot = self.ask(&json!({"op": "check-instances"}));
        assert!(!snapshot.to_string().contains("person@example.org"), "{snapshot}");
        snapshot["instances"][0].clone()
    }

    fn request_check(&mut self, peer: u64) {
        let request = json!({"op":"check-instances"});
        assert!(
            self.svc
                .handle_request(peer, true, false, &request, &mut self.log)
                .reply
                .is_none()
        );
    }

    fn settled(&mut self) -> Value {
        self.ask(&json!({"op": "instances"}))["instances"][0].clone()
    }

    fn load_models(&mut self) {
        let cwd = self.dir.0.to_str().unwrap().to_owned();
        self.settled();
        let models = json!({"op": "models", "instance": ID, "cwd": cwd, "refresh": true});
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
                    switches: Default::default(),
                    supported: true,
                    models: vec![ModelOption {
                        auto_unavailable: false,
                        id: model.into(),
                        name: "Gemini 4 Neon".into(),
                        provider: None,
                    }],
                    default_model: Some(model.into()),
                    modes: vec!["ask-first".into()],
                    forbidden: Vec::new(),
                    access_source: None,
                    requires_mode: false,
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
        self.target()["status"].clone()
    }

    fn target(&mut self) -> Value {
        let cwd = self.dir.0.to_str().unwrap().to_owned();
        let targets = self.ask(&json!({
            "op": "delegate-targets", "cwd": cwd, "instance": ID,
            "parent_instance": "main", "parent_mode": "full-access",
        }));
        targets["targets"][0].clone()
    }

    fn signs_out(&mut self) {
        self.answer(SIGNED_OUT);
        assert_eq!(self.check()["state"], "not-signed-in");
    }

    fn wait_until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            self.svc.on_probe_ready(&mut self.log);
            self.svc.on_wake(&mut self.log);
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn add_main(&mut self) {
        let main = self.dir.0.join("main");
        std::fs::write(&main, "#!/bin/sh\necho 2.4.1\n").unwrap();
        std::fs::set_permissions(&main, std::fs::Permissions::from_mode(0o755)).unwrap();
        let instance = json!({"id": "main", "kind": "opencode", "name": "Main", "program": main});
        let added = self.ask(&json!({"op": "add-instance", "instance": instance}));
        assert_eq!(added["reply"], "instance", "{added}");
        self.settled();
    }

    fn main_thread(&mut self) -> String {
        self.add_main();
        let sent = self.ask(&json!({
            "op": "send", "instance": "main", "text": "Hello", "cwd": self.dir.0, "mode": "full-access",
        }));
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(
            &mut self.svc,
            &self.handle,
            &mut self.log,
            &thread,
            "main",
            "full-access",
        );
        thread
    }

    fn turns(&mut self, thread: &str) -> Vec<Value> {
        let record = self.ask(&json!({"op": "resume", "thread": thread}));
        record["turns"].as_array().unwrap().clone()
    }

    fn starts_a_thread(&mut self) -> String {
        let cwd = self.dir.0.to_str().unwrap().to_owned();
        let sent = self.ask(&json!({"op": "send", "instance": ID, "text": "Hello", "cwd": cwd, "mode": "ask-first"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        sent["thread"].as_str().unwrap().to_owned()
    }

    fn opens_a_session(&mut self) {
        let thread = self.starts_a_thread();
        self.session_opens(&thread);
    }

    fn session_opens(&mut self, thread: &str) {
        drive_init_and_session(
            &mut self.svc,
            &self.handle,
            &mut self.log,
            thread,
            "session",
            "ask-first",
        );
    }

    fn hold_checks(&self) {
        std::fs::write(self.dir.0.join("agy.wait"), "").unwrap();
    }

    fn check_is_held(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.dir.0.join("agy.waiting").exists() {
            assert!(Instant::now() < deadline, "the check never started");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn release_checks(&self) {
        std::fs::remove_file(self.dir.0.join("agy.wait")).unwrap();
    }

    fn desktop_locks(&mut self, fulcrum: &FakeFulcrum, locked: bool) {
        self.keyring.set_locked(locked);
        fulcrum.set_locked(locked);
        readable(self.svc.fulcrum_wayland_fd().unwrap());
        self.svc.frames_on_fulcrum_wayland_readable();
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
    rig.add_main();
    assert_eq!(rig.delegation(), "available");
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

#[test]
fn a_secret_that_cannot_be_read_leaves_antigravity_unasked_and_working() {
    let mut rig = Rig::new(SIGNED_OUT, |instance, _| {
        instance.sensitive_env = vec!["GEMINI_API_KEY".into()];
    });
    rig.keyring.seed(ID, "GEMINI_API_KEY", "example");
    for failure in [KeyringError::Failed, KeyringError::Locked] {
        rig.check();
        assert_eq!(rig.settled()["state"], "not-signed-in");
        let asked = rig.times_asked();
        rig.keyring.fail_next(failure("the keyring did not answer".into()));
        let shown = rig.check();
        assert_eq!(shown["state"], "ready", "{shown}");
        assert_eq!(rig.times_asked(), asked);
        rig.starts_a_thread();
    }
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
    rig.add_main();
    let target = rig.target();
    assert_eq!(target["status"], "available", "{target}");
    assert_eq!(target["read_only"]["status"], "unsupported-settings", "{target}");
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

#[test]
fn a_terminal_sign_in_to_antigravity_shows_after_its_next_use() {
    let mut rig = Rig::new(SIGNED_OUT, |_, _| {});
    let uses: [fn(&mut Rig); 2] = [Rig::load_models, Rig::opens_a_session];
    for used in uses {
        rig.signs_out();
        rig.answer(SIGNED_IN);
        used(&mut rig);
        rig.wait_until("the sign-in was never shown", |rig| {
            rig.settled()["state"] == "signed-in"
        });
    }
    rig.signs_out();
    let asked = rig.times_asked();
    rig.load_models();
    assert_eq!(rig.check()["state"], "not-signed-in");
    assert_eq!(rig.times_asked(), asked + 2);
}

#[test]
fn antigravity_shown_as_not_signed_in_still_takes_every_kind_of_work() {
    let mut rig = Rig::new(SIGNED_IN, |_, _| {});
    rig.load_models();
    let thread = rig.main_thread();
    rig.signs_out();
    let asked = rig.times_asked();
    assert_eq!(rig.delegation(), "available");
    let targets = rig.ask(&json!({"op": "delegate-targets", "thread": thread, "instance": ID}));
    assert_eq!(targets["targets"][0]["status"], "available", "{targets}");

    let target = json!({"instance": ID, "model": "gemini-4-neon", "effort": "high"});
    let mut exact = target.clone();
    exact["kind"] = "exact".into();
    exact["access"] = "files-only".into();
    let queued = rig.ask(&json!({"op": "send", "thread": thread, "text": "Review this", "delegate": exact}));
    assert_eq!(queued["reply"], "queued", "{queued}");

    let mut assignment = target;
    assignment["brief"] = "Review the chapter.".into();
    assignment["access"] = "files-only".into();
    let delegated = rig.call(
        &thread,
        "delegate",
        &json!({"key": "chapter", "assignments": [assignment]}),
    );
    assert_eq!(delegated["ok"], true, "{delegated}");

    finish_turn(&mut rig.svc, &rig.handle, &mut rig.log, &thread, 1);
    rig.wait_until("the queued message was not sent", |rig| rig.turns(&thread).len() == 2);

    assert_eq!(rig.times_asked(), asked);
    assert_eq!(rig.settled()["state"], "not-signed-in");

    let mut rig = rig.restarted();
    assert_eq!(rig.settled()["state"], "not-signed-in");
    let task = rig.ask(&json!({"op": "tasks", "thread": thread}))["tasks"][0].clone();
    assert_eq!(task["recovery"]["state"], "unsent", "{task}");
    let resumed = rig.ask(&json!({
        "op": "recover-tasks", "thread": thread, "group": task["group"],
        "revision": task["recovery"]["revision"], "action": {"kind": "resume", "task": task["id"]},
    }));
    assert_eq!(resumed["reply"], "ok", "{resumed}");
}

#[test]
fn antigravity_shown_as_not_signed_in_still_makes_images() {
    let mut rig = Rig::new(SIGNED_OUT, |_, dir| {
        std::fs::write(dir.0.join("agy.version"), "1.6.1").unwrap();
    });
    rig.signs_out();
    let image = json!({"op": "generate-image", "prompt": "A paper kite"});
    let started = rig.svc.handle_request(7, true, false, &image, &mut rig.log);
    assert!(started.reply.is_none(), "{:?}", started.reply);
    rig.wait_until("the image was not started", |rig| {
        let launched = rig.handle.launch_options();
        launched.iter().any(|(_, options)| options.image_generation.is_some())
    });
}

#[test]
fn the_clis_own_refusal_reaches_the_thread_of_a_signed_out_antigravity() {
    let mut rig = Rig::new(SIGNED_OUT, |_, _| {});
    rig.signs_out();
    let thread = rig.starts_a_thread();
    drive_harness_start(&mut rig.svc, &mut rig.log, &thread);
    let message = "Authentication required. Sign in with `crowbar-agent login`, then try again.";
    rig.handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::SessionFailed {
            thread_id: thread.clone(),
            turn: 1,
            failure: message.into(),
            no_models: false,
        },
    ]);
    rig.svc.on_harness_readable(&mut rig.log);
    let turns = rig.turns(&thread);
    assert_eq!(turns[0]["state"], "failed", "{turns:?}");
    assert_eq!(turns[0]["error"], message, "{turns:?}");
}

#[test]
fn launch_arguments_that_can_pick_other_credentials_leave_antigravity_usable() {
    for args in [
        &["acp", "--gemini-dir", "/elsewhere"][..],
        &["acp", "--gemini-dir=/elsewhere"],
        &["acp", "--gemini_dir", "/elsewhere"],
        &["acp", "-gemini-dir", "/elsewhere"],
        &["acp", "--gemini-dir", "", "--gemini-dir", "/elsewhere"],
        &["acp", "--app-data-dir", "elsewhere"],
        &["acp", "--app_data_dir=elsewhere"],
        &["acp", "--cli_dir_name", "elsewhere"],
        &["acp", "--use_stubby_auth"],
        &["acp", "--unknown"],
    ] {
        for own_folder in [None, Some("/own")] {
            for answer in [SIGNED_IN, SIGNED_OUT] {
                let mut rig = Rig::new(answer, |instance, _| {
                    instance.args = args.iter().map(|arg| (*arg).into()).collect();
                    instance.config_dir = own_folder.map(Into::into);
                });
                assert_eq!(rig.check()["state"], "ready", "{args:?} {own_folder:?} {answer}");
            }
        }
    }
    let mut rig = Rig::new(SIGNED_OUT, |instance, _| {
        instance.args = ["acp", "--stdio", "--sandbox", "--disable-telemetry"]
            .map(Into::into)
            .into();
    });
    assert_eq!(rig.check()["state"], "not-signed-in");
}

fn readable(fd: RawFd) {
    let mut ready = [libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }];
    assert_eq!(crowbar_lever::sys::poll(&mut ready, 20_000).unwrap(), 1);
}

#[test]
fn a_desktop_unlock_during_the_first_check_still_asks_antigravity_who_is_signed_in() {
    let desktop = TempDir::new();
    let fulcrum = FakeFulcrum::start(&desktop.0, enriched_snapshot_a());
    let mut rig = Rig::on_desktop(
        SIGNED_IN,
        MemoryKeyring::locked(),
        Some(fulcrum.sock.clone()),
        |_, dir| std::fs::write(dir.0.join("agy.wait"), "").unwrap(),
    );
    rig.check_is_held();
    rig.desktop_locks(&fulcrum, true);
    rig.desktop_locks(&fulcrum, false);
    rig.release_checks();
    assert_eq!(rig.settled()["state"], "signed-in");
}

#[test]
fn a_desktop_unlock_while_an_opened_session_rechecks_antigravity_still_shows_the_sign_in() {
    let desktop = TempDir::new();
    let fulcrum = FakeFulcrum::start(&desktop.0, enriched_snapshot_a());
    let mut rig = Rig::on_desktop(
        SIGNED_OUT,
        MemoryKeyring::unlocked(),
        Some(fulcrum.sock.clone()),
        |_, _| {},
    );
    rig.signs_out();
    let thread = rig.starts_a_thread();
    rig.answer(SIGNED_IN);
    rig.desktop_locks(&fulcrum, true);
    rig.hold_checks();
    rig.session_opens(&thread);
    rig.check_is_held();
    rig.desktop_locks(&fulcrum, false);
    rig.release_checks();
    rig.wait_until("the sign-in was never shown", |rig| {
        rig.settled()["state"] == "signed-in"
    });
}

#[test]
fn a_send_right_after_an_unlock_leaves_antigravity_to_be_asked_who_is_signed_in() {
    for checked in [false, true] {
        let mut rig = Rig::on_desktop(SIGNED_IN, MemoryKeyring::locked(), None, |instance, _| {
            instance.sensitive_env = vec!["API_KEY".into()];
        });
        readable(rig.svc.probe_fd().unwrap());
        if checked {
            assert_eq!(rig.settled()["state"], "locked");
        }
        rig.keyring.set_locked(false);
        rig.keyring.seed(ID, "API_KEY", "value");
        let send = json!({"op": "send", "instance": ID, "text": "Hello", "cwd": rig.dir.0, "mode": "ask-first"});
        let sent = rig.ask(&send);
        if checked {
            assert_eq!(sent["code"], "locked", "{sent}");
            rig.svc.on_keyring_changed(&mut rig.log);
        } else {
            assert_eq!(sent["reply"], "sent", "{sent}");
        }
        assert_eq!(rig.settled()["state"], "signed-in", "checked: {checked}");
    }
}

fn codex_with_account(keyring: Arc<MemoryKeyring>, sensitive: bool) -> Rig {
    let dir = TempDir::new();
    let program = dir.0.join("codex");
    std::fs::write(
        &program,
        r#"#!/bin/sh
if [ "$1" = --version ]; then
    if [ -e "$0.version-wait" ]; then touch "$0.version-waiting"; fi
    while [ -e "$0.version-wait" ]; do sleep 0.01; done
    echo 'codex-cli 0.180.0'
    exit 0
fi
read -r line
echo '{"id":0,"result":{}}'
read -r line
read -r line
case "$line" in *account/read*) ;; *) exit 1;; esac
echo asked >> "$0.calls"
[ ! -e "$0.no-answer" ] || exit 0
if [ -e "$0.wait" ]; then
    if [ "$API_KEY" = example ]; then touch "$0.saw-key"; fi
    touch "$0.waiting"
fi
while [ -e "$0.wait" ]; do sleep 0.01; done
echo '{"id":1,"result":{"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":"work@example.org"}}}'
cat >/dev/null
"#,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut instance: HarnessInstanceConfig = serde_json::from_value(json!({
        "id":"work","name":"Work","kind":"codex","program":program,"config_dir":dir.0
    }))
    .unwrap();
    if sensitive {
        instance.sensitive_env = vec!["API_KEY".into()];
    }
    let settings = LeverSettings {
        instances: vec![instance],
        ..Default::default()
    };
    Rig::start(dir, settings, keyring, None)
}

fn codex_checking_first_secret() -> Rig {
    let mut rig = codex_with_account(MemoryKeyring::unlocked(), false);
    assert_eq!(rig.settled()["state"], "signed-in");
    std::fs::write(rig.dir.0.join("codex.wait"), "").unwrap();
    let set = json!({"op":"set-instance-secret","instance":"work","name":"API_KEY","value":"example"});
    assert_eq!(rig.ask(&set)["reply"], "instance");
    rig.wait_until("the first secret check never started", |rig| {
        rig.dir.0.join("codex.waiting").exists()
    });
    rig
}

fn read_codex_offer(rig: &mut Rig) {
    let models = json!({"op":"models","instance":"work"});
    assert!(
        rig.svc
            .handle_request(8, true, false, &models, &mut rig.log)
            .reply
            .is_none()
    );
    let mut catalog = one_model_catalog("alpha");
    catalog.modes = vec!["read-only".into()];
    rig.handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: common::home_dir(),
            result: Ok(catalog),
        },
    ]);
    let replies = rig.svc.on_harness_readable(&mut rig.log).replies;
    assert_eq!(replies[0].message["default"], "alpha");
}

#[test]
fn a_first_secret_check_keeps_its_codex_answer_only_when_the_launch_keys_match() {
    for removed in [true, false] {
        let mut rig = codex_checking_first_secret();
        let before = rig.account_calls("codex");
        if removed {
            rig.keyring.remove("work", "API_KEY").unwrap();
        }
        read_codex_offer(&mut rig);
        std::fs::write(rig.dir.0.join("codex.no-answer"), "").unwrap();
        std::fs::remove_file(rig.dir.0.join("codex.wait")).unwrap();
        let settled = rig.settled();
        assert_eq!(settled["state"], if removed { "sign-in-unknown" } else { "signed-in" });
        assert_eq!(rig.account_calls("codex") - before, usize::from(removed));
        let checked = rig.check();
        assert_eq!(checked["state"], settled["state"]);
        let send = json!({"op":"send","instance":"work","text":"hello","mode":"read-only","cwd":common::home_dir()});
        if removed {
            assert!(checked["signed_in_as"].is_null());
            assert_eq!(rig.ask(&send)["code"], "refused");
        } else {
            assert_eq!(checked["signed_in_as"], "work@example.org");
            let sent = rig.ask(&send);
            assert_eq!(sent["reply"], "sent", "{sent}");
        }
    }
}

#[test]
fn a_codex_account_check_reports_the_keys_it_read_after_the_version_check() {
    for added in [true, false] {
        let keyring = MemoryKeyring::unlocked();
        if !added {
            keyring.seed("work", "API_KEY", "example");
        }
        let mut rig = codex_with_account(keyring, true);
        assert_eq!(rig.settled()["state"], "signed-in");
        let before = rig.account_calls("codex");
        let version = rig.dir.0.join("codex.version-wait");
        let account = rig.dir.0.join("codex.wait");
        std::fs::write(&version, "").unwrap();
        std::fs::write(&account, "").unwrap();
        rig.request_check(7);
        rig.wait_until("the version check never started", |rig| {
            rig.dir.0.join("codex.version-waiting").exists()
        });
        if added {
            rig.keyring.seed("work", "API_KEY", "example");
        } else {
            rig.keyring.remove("work", "API_KEY").unwrap();
        }
        std::fs::remove_file(version).unwrap();
        rig.wait_until("the account check never started", |rig| {
            rig.dir.0.join("codex.waiting").exists()
        });
        assert_eq!(rig.dir.0.join("codex.saw-key").exists(), added);
        read_codex_offer(&mut rig);
        std::fs::write(rig.dir.0.join("codex.no-answer"), "").unwrap();
        std::fs::remove_file(account).unwrap();
        let checked = &rig.wait_for_reply(7)["instances"][0];
        let expected = if added { json!(["API_KEY"]) } else { Value::Null };
        for result in [checked, &rig.check()] {
            assert_eq!(result["state"], "signed-in");
            assert_eq!(result["signed_in_as"], "work@example.org");
            assert_eq!(result["sensitive_env_set"], expected);
        }
        assert_eq!(rig.account_calls("codex") - before, 2);
    }
}

#[test]
fn a_pending_codex_account_answer_survives_only_if_it_saw_the_same_new_key_as_the_launch() {
    for (saw_key, removed) in [(false, false), (true, false), (true, true)] {
        let mut rig = codex_with_account(MemoryKeyring::unlocked(), true);
        assert_eq!(rig.settled()["state"], "signed-in");
        let wait = rig.dir.0.join("codex.wait");
        std::fs::write(&wait, "").unwrap();
        if saw_key {
            rig.keyring.seed("work", "API_KEY", "example");
        }
        rig.request_check(7);
        rig.wait_until("the older check never started", |rig| {
            rig.dir.0.join("codex.waiting").exists()
        });
        if !saw_key {
            rig.keyring.seed("work", "API_KEY", "example");
        } else if removed {
            rig.keyring.remove("work", "API_KEY").unwrap();
        }
        read_codex_offer(&mut rig);
        std::fs::write(rig.dir.0.join("codex.no-answer"), "").unwrap();
        std::fs::remove_file(wait).unwrap();
        let reply = rig.wait_for_reply(7);
        let result = &reply["instances"][0];
        let expected = if removed { Value::Null } else { json!(["API_KEY"]) };
        assert_eq!(result["sensitive_env_set"], expected);
        if saw_key {
            assert_eq!(result["state"], "signed-in");
            assert_eq!(result["signed_in_as"], "work@example.org");
        } else {
            assert_eq!(result["state"], "sign-in-unknown");
            assert!(result["signed_in_as"].is_null());
        }
    }
}

fn assert_codex_replies(rig: &mut Rig, keys: Value) {
    let mut peers = Vec::new();
    while peers.len() < 2 {
        readable(rig.svc.probe_fd().unwrap());
        for reply in rig.svc.on_probe_ready(&mut rig.log).replies {
            let instance = &reply.message["instances"][0];
            assert_eq!(instance["state"], "signed-in", "peer {}", reply.peer_id);
            assert_eq!(instance["signed_in_as"], "work@example.org");
            assert_eq!(instance["sensitive_env_set"], keys);
            peers.push(reply.peer_id);
        }
    }
    peers.sort_unstable();
    assert_eq!(peers, [7, 8]);
}

fn wait_for_result_and_completion(fd: RawFd) {
    use std::io::Read;

    let mut wakes = std::fs::File::open(format!("/proc/self/fd/{fd}")).unwrap();
    readable(fd);
    wakes.read_exact(&mut [0]).unwrap();
    readable(fd);
}

#[test]
fn a_finished_check_with_old_keys_uses_the_next_check_already_running_with_the_new_keys() {
    for removed in [false, true] {
        let mut rig = codex_with_account(MemoryKeyring::unlocked(), true);
        assert_eq!(rig.settled()["state"], "signed-in");
        let before = rig.account_calls("codex");
        let wait = rig.dir.0.join("codex.wait");
        let waiting = rig.dir.0.join("codex.waiting");
        std::fs::write(&wait, "").unwrap();
        rig.request_check(7);
        rig.wait_until("the older check never started", |_| waiting.exists());
        rig.keyring.seed("work", "API_KEY", "example");
        read_codex_offer(&mut rig);
        rig.request_check(8);
        if removed {
            rig.keyring.remove("work", "API_KEY").unwrap();
        }
        assert!(rig.svc.on_probe_ready(&mut rig.log).replies.is_empty());
        std::fs::remove_file(&waiting).unwrap();
        std::fs::remove_file(&wait).unwrap();
        wait_for_result_and_completion(rig.svc.probe_fd().unwrap());
        std::fs::write(&wait, "").unwrap();
        assert!(rig.svc.on_probe_ready(&mut rig.log).replies.is_empty());
        rig.wait_until("the queued check never started", |_| waiting.exists());
        if removed {
            let send =
                json!({"op":"send","instance":"work","text":"hello","mode":"read-only","cwd":common::home_dir()});
            let sent = rig.ask(&send);
            assert_eq!(sent["reply"], "sent", "{sent}");
        }
        std::fs::write(rig.dir.0.join("codex.no-answer"), "").unwrap();
        std::fs::remove_file(wait).unwrap();
        let keys = if removed { Value::Null } else { json!(["API_KEY"]) };
        assert_codex_replies(&mut rig, keys);
        assert_eq!(rig.account_calls("codex") - before, 2);
    }
}

#[test]
fn a_background_lookup_cannot_reuse_keys_a_newer_send_saw_removed() {
    let mut rig = codex_checking_first_secret();
    let owners = Arc::strong_count(&rig.keyring);
    let commands = rig.ask(&json!({"op":"commands","instance":"work"}));
    assert_eq!(commands["known"], false, "{commands}");
    rig.wait_until("the background key read did not finish", |rig| {
        Arc::strong_count(&rig.keyring) == owners
    });
    assert_eq!(rig.handle.spawns(), 0);
    rig.keyring.remove("work", "API_KEY").unwrap();
    let send = json!({"op":"send","instance":"work","text":"hello","mode":"read-only","cwd":common::home_dir()});
    let sent = rig.ask(&send);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, thread, "active", "read-only");
    std::fs::remove_file(rig.dir.0.join("codex.wait")).unwrap();
    settle_instances(&mut rig.svc, &mut rig.log);
    assert_eq!(rig.settled()["signed_in_as"], "work@example.org");
    std::fs::write(rig.dir.0.join("codex.no-answer"), "").unwrap();
    rig.wait_until("the background lookup never started", |rig| rig.handle.spawns() == 2);
    assert!(!rig.svc.thread_harness_stale(thread));
    let result = rig.settled();
    assert!(result.get("sensitive_env_set").is_none());
    assert_eq!(result["signed_in_as"], "work@example.org");
}

#[test]
fn an_immediate_startup_send_preserves_the_offer_and_session_with_unchanged_keys() {
    let keyring = MemoryKeyring::unlocked();
    keyring.seed("work", "API_KEY", "example");
    let mut rig = codex_with_account(keyring, true);
    assert_eq!(rig.settled()["state"], "signed-in");
    let home = common::home_dir();
    read_catalog(&mut rig.svc, &rig.handle, &mut rig.log, &home, "alpha", "high");
    std::fs::write(rig.dir.0.join("codex.no-answer"), "").unwrap();
    let mut rig = rig.restarted();
    let send = json!({"op":"send","instance":"work","text":"hello","mode":"read-only","cwd":home});
    let sent = rig
        .svc
        .handle_request(7, true, false, &send, &mut rig.log)
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{}", sent["code"]);
    let thread = sent["thread"].as_str().unwrap();
    assert!(!rig.svc.thread_harness_stale(thread));
    assert_eq!(rig.settled()["state"], "sign-in-unknown");
    let models = json!({"op":"models","instance":"work"});
    let cached = rig.ask(&models);
    assert_eq!(cached["default"], "alpha", "{}", cached["code"]);
    assert!(!rig.svc.thread_harness_stale(thread));
    let mut rig = rig.restarted();
    assert_eq!(rig.settled()["state"], "sign-in-unknown");
    assert_eq!(rig.ask(&models)["default"], "alpha");
}

#[test]
fn confirming_the_same_keys_in_declaration_order_keeps_a_new_session_current() {
    let mut rig = codex_with_account(MemoryKeyring::unlocked(), true);
    assert_eq!(rig.settled()["state"], "signed-in");
    let set = |key| json!({"op":"set-instance-secret","instance":"work","name":key,"value":"example"});
    assert_eq!(rig.ask(&set("SECOND_KEY"))["reply"], "instance");
    assert_eq!(rig.settled()["sensitive_env_set"], json!(["SECOND_KEY"]));
    let wait = rig.dir.0.join("codex.wait");
    std::fs::write(&wait, "").unwrap();
    assert_eq!(rig.ask(&set("API_KEY"))["reply"], "instance");
    let send = json!({"op":"send","instance":"work","text":"hello","mode":"read-only","cwd":common::home_dir()});
    let sent = rig.ask(&send);
    assert_eq!(sent["reply"], "sent", "{}", sent["code"]);
    let thread = sent["thread"].as_str().unwrap();
    drive_harness_start(&mut rig.svc, &mut rig.log, thread);
    assert!(!rig.svc.thread_harness_stale(thread));
    std::fs::remove_file(wait).unwrap();
    assert_eq!(rig.settled()["sensitive_env_set"], json!(["API_KEY", "SECOND_KEY"]));
    assert!(!rig.svc.thread_harness_stale(thread));
}

#[test]
fn a_key_edit_just_after_unlock_preserves_a_session_using_another_stored_key() {
    for remove in [false, true] {
        let keyring = MemoryKeyring::unlocked();
        keyring.seed("work", "API_KEY", "example");
        let mut rig = codex_with_account(keyring, true);
        let set = json!({"op":"set-instance-secret","instance":"work","name":"SECOND_KEY","value":"example"});
        assert_eq!(rig.settled()["state"], "signed-in");
        assert_eq!(rig.ask(&set)["reply"], "instance");
        assert_eq!(rig.settled()["sensitive_env_set"], json!(["API_KEY", "SECOND_KEY"]));
        rig.keyring.set_locked(true);
        let mut rig = rig.restarted();
        assert_eq!(rig.settled()["state"], "locked");
        rig.keyring.set_locked(false);
        let wait = rig.dir.0.join("codex.wait");
        std::fs::write(&wait, "").unwrap();
        let edit = if remove {
            json!({"op":"remove-instance-secret","instance":"work","name":"SECOND_KEY"})
        } else {
            json!({"value":"replacement", "op":"set-instance-secret","instance":"work","name":"SECOND_KEY"})
        };
        assert_eq!(rig.ask(&edit)["reply"], "instance");
        let send = json!({"op":"send","instance":"work","text":"hello","mode":"read-only","cwd":common::home_dir()});
        let sent = rig.ask(&send);
        assert_eq!(sent["reply"], "sent", "{}", sent["code"]);
        let thread = sent["thread"].as_str().unwrap();
        drive_harness_start(&mut rig.svc, &mut rig.log, thread);
        assert!(!rig.svc.thread_harness_stale(thread));
        std::fs::remove_file(wait).unwrap();
        assert_eq!(rig.settled()["state"], "signed-in");
        assert!(!rig.svc.thread_harness_stale(thread), "removed: {remove}");
    }
}

#[test]
fn the_first_keyring_unlock_preserves_an_offer_across_restarts() {
    let keyring = MemoryKeyring::unlocked();
    keyring.seed("work", "API_KEY", "example");
    let mut rig = codex_with_account(keyring, true);
    assert_eq!(rig.settled()["state"], "signed-in");
    read_catalog(
        &mut rig.svc,
        &rig.handle,
        &mut rig.log,
        &common::home_dir(),
        "alpha",
        "high",
    );
    std::fs::write(rig.dir.0.join("codex.no-answer"), "").unwrap();
    let models = json!({"op":"models","instance":"work"});
    for notification in [true, false] {
        rig.keyring.set_locked(true);
        rig = rig.restarted();
        assert_eq!(rig.settled()["state"], "locked");
        assert_eq!(rig.ask(&models)["code"], "locked");
        rig.keyring.set_locked(false);
        let unlocked = if notification {
            rig.svc.on_keyring_changed(&mut rig.log);
            rig.settled()
        } else {
            rig.check()
        };
        assert_eq!(unlocked["state"], "sign-in-unknown");
        let cached = rig.ask(&models);
        assert_eq!(cached["default"], "alpha", "{}", cached["code"]);
        assert_eq!(rig.handle.spawns(), 0);
    }
    rig = rig.restarted();
    assert_eq!(rig.settled()["state"], "sign-in-unknown");
    assert_eq!(rig.ask(&models)["default"], "alpha");
    assert_eq!(rig.handle.spawns(), 0);
}

fn claude_account(key: Option<&str>) -> Rig {
    let dir = TempDir::new();
    let program = dir.0.join("claude");
    std::fs::write(
        &program,
        r#"#!/bin/sh
if [ "$1" = --version ]; then
    if [ -e "$0.version-wait" ]; then touch "$0.version-waiting"; fi
    while [ -e "$0.version-wait" ]; do sleep 0.01; done
    [ ! -e "$0.no-version" ] || exit 0
    echo '2.1.345 (Claude Code)'
    exit 0
fi
read -r line
echo asked >> "$0.calls"
while [ -e "$0.wait" ]; do sleep 0.01; done
[ ! -e "$0.no-answer" ] || exit 0
if [ -e "$0.response" ]; then cat "$0.response"; exit 0; fi
account='{"apiKeySource":"environment"}'
[ ! -e "$0.signed-out" ] || account='{"tokenSource":"none"}'
printf '{"type":"control_response","response":{"request_id":"probe_init","subtype":"success","response":{"account":%s,"claude_code_version":"2.1.345"}}}\n' "$account"
"#,
    ).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        dir.0.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"old@example.org"}}"#,
    )
    .unwrap();
    let mut instance: HarnessInstanceConfig = serde_json::from_value(json!({
        "id":"work","name":"Work","kind":"claude-code","program":program,"config_dir":dir.0,
        "env":{"ANTHROPIC_AUTH_TOKEN":"","CLAUDE_CODE_OAUTH_TOKEN":""}
    }))
    .unwrap();
    let keyring = MemoryKeyring::unlocked();
    instance.sensitive_env = key.into_iter().map(str::to_owned).collect();
    if key == Some("ANTHROPIC_API_KEY") {
        keyring.seed("work", "ANTHROPIC_API_KEY", "example");
    } else {
        instance.env.insert("ANTHROPIC_API_KEY".into(), String::new());
        std::fs::write(dir.0.join(".credentials.json"), r#"{"fixture":true}"#).unwrap();
        std::fs::write(dir.0.join("claude.no-answer"), "").unwrap();
    }
    Rig::start(
        dir,
        LeverSettings {
            instances: vec![instance],
            ..Default::default()
        },
        keyring,
        None,
    )
}

#[test]
fn an_anonymous_claude_account_survives_unlock_and_a_missed_refresh() {
    let mut rig = claude_account(Some("ANTHROPIC_API_KEY"));
    let first = rig.settled();
    assert_eq!(first["state"], "signed-in");
    assert!(first["signed_in_as"].is_null());
    rig.keyring.set_locked(true);
    rig.svc.on_keyring_changed(&mut rig.log);
    assert_eq!(rig.settled()["state"], "locked");
    std::fs::write(rig.dir.0.join("claude.no-answer"), "").unwrap();
    rig.keyring.set_locked(false);
    rig.svc.on_keyring_changed(&mut rig.log);
    let unlocked = rig.settled();
    assert_eq!(unlocked["state"], "signed-in");
    assert_eq!(unlocked["signed_in_as"], Value::Null);
    let missed = rig.check();
    assert_eq!(missed["state"], "signed-in");
    assert!(missed["signed_in_as"].is_null());
}

#[test]
fn adding_a_claude_sign_in_key_still_asks_the_harness_for_its_account() {
    let mut rig = claude_account(Some("ANTHROPIC_API_KEY"));
    assert_eq!(rig.settled()["state"], "signed-in");
    rig.keyring.remove("work", "ANTHROPIC_API_KEY").unwrap();
    rig.svc.on_keyring_changed(&mut rig.log);
    assert_eq!(rig.settled()["state"], "signed-in");
    let before = rig.account_calls("claude");
    rig.keyring.seed("work", "ANTHROPIC_API_KEY", "example");
    rig.svc.on_keyring_changed(&mut rig.log);
    let result = rig.settled();
    assert_eq!(rig.account_calls("claude") - before, 1);
    assert_eq!(result["state"], "signed-in");
    assert!(result["signed_in_as"].is_null());
}

#[test]
fn removing_a_claude_sign_in_key_checks_for_revoked_local_credentials() {
    let mut rig = claude_account(Some("ANTHROPIC_API_KEY"));
    assert_eq!(rig.settled()["state"], "signed-in");
    std::fs::write(rig.dir.0.join(".credentials.json"), r#"{"fixture":true}"#).unwrap();
    std::fs::write(rig.dir.0.join("claude.signed-out"), "").unwrap();
    rig.keyring.remove("work", "ANTHROPIC_API_KEY").unwrap();
    rig.svc.on_keyring_changed(&mut rig.log);
    let result = rig.settled();
    assert_eq!(result["state"], "not-signed-in");
    assert!(result["signed_in_as"].is_null());
    rig.svc.on_keyring_changed(&mut rig.log);
    let repeated = rig.settled();
    assert_eq!(repeated["state"], "not-signed-in");
    assert!(repeated["signed_in_as"].is_null());
    rig.keyring.set_locked(true);
    rig.svc.on_keyring_changed(&mut rig.log);
    assert_eq!(rig.settled()["state"], "locked");
    let before = rig.account_calls("claude");
    let wait = rig.dir.0.join("claude.wait");
    std::fs::write(&wait, "").unwrap();
    rig.keyring.set_locked(false);
    rig.svc.on_keyring_changed(&mut rig.log);
    rig.wait_until("the account check never started", |rig| {
        rig.account_calls("claude") > before
    });
    let pending = rig.ask(&json!({"op":"status"}));
    std::fs::remove_file(wait).unwrap();
    assert_eq!(pending["harnesses"][0]["state"], "checking-sign-in");
    assert_eq!(rig.settled()["state"], "not-signed-in");
    std::fs::write(rig.dir.0.join("claude.no-answer"), "").unwrap();
    let missed = rig.check();
    assert_eq!(missed["state"], "not-signed-in");
    assert!(missed["signed_in_as"].is_null());
    rig.keyring.set_locked(true);
    rig.svc.on_keyring_changed(&mut rig.log);
    assert_eq!(rig.settled()["state"], "locked");
    rig.keyring.set_locked(false);
    rig.svc.on_keyring_changed(&mut rig.log);
    let unlocked = rig.settled();
    assert_eq!(unlocked["state"], "not-signed-in");
    assert!(unlocked["signed_in_as"].is_null());
    std::fs::remove_file(rig.dir.0.join(".credentials.json")).unwrap();
    assert_eq!(rig.check()["state"], "not-signed-in");
    std::fs::remove_file(rig.dir.0.join("claude.no-answer")).unwrap();
    std::fs::remove_file(rig.dir.0.join("claude.signed-out")).unwrap();
    assert_eq!(rig.check()["state"], "signed-in");
}

fn account_reply(who: Option<&str>) -> HarnessEvent {
    HarnessEvent::AccountChecked {
        request: crowbar_lever::harness::AccountRequest::start(),
        authenticated: who.is_some(),
        signed_in_as: who.map(str::to_owned),
    }
}

fn read_claude_offer(rig: &mut Rig, who: Option<&str>) {
    rig.handle.push_event(account_reply(who));
    read_catalog(
        &mut rig.svc,
        &rig.handle,
        &mut rig.log,
        &common::home_dir(),
        "alpha",
        "high",
    );
}

fn assert_claude_offer(rig: &mut Rig, spawns: usize) {
    let models = json!({"op":"models","instance":"work"});
    let cached = rig
        .svc
        .handle_request(8, true, false, &models, &mut rig.log)
        .reply
        .expect("the Model offer should be cached");
    assert_eq!(cached["default"], "alpha");
    assert_eq!(rig.handle.spawns(), spawns);
}

fn answer_commands_probe(rig: &mut Rig, who: Option<&str>) {
    let commands = rig.ask(&json!({"op":"commands","instance":"work"}));
    assert_eq!(commands["known"], false, "{commands}");
    answer_background_probe(rig, account_reply(who), 1);
}

fn answer_background_probe(rig: &mut Rig, account: HarnessEvent, spawns: usize) {
    rig.wait_until("the background lookup never started", |rig| {
        rig.handle.spawns() == spawns
    });
    rig.handle.push_events([account, HarnessEvent::Initialized]);
    rig.svc.on_harness_readable(&mut rig.log);
    let cwd = common::home_dir();
    assert!(
        rig.handle
            .calls()
            .contains(&RecordedCall::ProbeModels { cwd: cwd.clone() })
    );
    let mut catalog = one_model_catalog("alpha");
    catalog.efforts.insert("alpha".into(), levels("high"));
    rig.handle.push_event(HarnessEvent::ModelsProbed {
        cwd,
        result: Ok(catalog),
    });
    rig.svc.on_harness_readable(&mut rig.log);
}

#[test]
fn a_background_model_lookup_after_external_key_removal_accepts_a_signed_out_answer() {
    let mut rig = claude_account(Some("ANTHROPIC_API_KEY"));
    assert_eq!(rig.settled()["state"], "signed-in");
    rig.keyring.remove("work", "ANTHROPIC_API_KEY").unwrap();
    std::fs::write(rig.dir.0.join("claude.no-answer"), "").unwrap();
    answer_commands_probe(&mut rig, None);
    let result = rig.settled();
    assert_eq!(result["state"], "not-signed-in");
    assert!(result["signed_in_as"].is_null());
    assert!(result.get("sensitive_env_set").is_none());
}

#[test]
fn a_background_model_lookup_after_external_key_addition_keeps_its_account_and_offer() {
    let mut rig = claude_account(Some("PRIVATE_FLAG"));
    assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
    rig.keyring.seed("work", "PRIVATE_FLAG", "example");
    answer_commands_probe(&mut rig, Some("person@example.org"));
    assert_eq!(rig.settled()["signed_in_as"], "person@example.org");
    let checked = &rig.ask(&json!({"op":"check-instances"}))["instances"][0];
    assert_eq!(checked["signed_in_as"], "person@example.org");
    assert_eq!(checked["sensitive_env_set"], json!(["PRIVATE_FLAG"]));
    assert_claude_offer(&mut rig, 1);
    let mut rig = rig.restarted();
    rig.settled();
    assert_claude_offer(&mut rig, 0);
}

#[test]
fn an_agent_model_lookup_after_external_key_addition_returns_and_keeps_the_fresh_offer() {
    let mut rig = claude_account(Some("PRIVATE_FLAG"));
    let thread = rig.main_thread();
    assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
    let (auth, token) = mcp_credentials(&rig.handle, &thread);
    let request = json!({
        "op":"mcp-call", "tool":"list_harnesses", "auth":auth, "session":token, "meta_session":"main",
        "arguments":{"instance":"work", "refresh":true}
    });
    rig.keyring.seed("work", "PRIVATE_FLAG", "example");
    let outcome = rig.svc.handle_request(7, false, true, &request, &mut rig.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    answer_background_probe(&mut rig, account_reply(Some("person@example.org")), 2);
    let reply = rig.wait_for_reply(7);
    assert_eq!(reply["ok"], true, "{reply}");
    let result: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["instances"][0]["default_model"], "alpha");
    let checked = &rig.ask(&json!({"op":"check-instances"}))["instances"][0];
    assert_eq!(checked["signed_in_as"], "person@example.org");
    assert_claude_offer(&mut rig, 2);
}

#[test]
fn a_model_probe_confirms_the_account_while_the_first_saved_key_is_being_checked() {
    for (declared, removed, earlier_answer) in [
        (false, false, false),
        (false, true, false),
        (false, false, true),
        (true, false, true),
    ] {
        let mut rig = claude_account(declared.then_some("PRIVATE_FLAG"));
        assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
        if earlier_answer {
            std::fs::remove_file(rig.dir.0.join("claude.no-answer")).unwrap();
        }
        let before = rig.account_calls("claude");
        let wait = rig.dir.0.join("claude.wait");
        std::fs::write(&wait, "").unwrap();
        let set = json!({"op":"set-instance-secret","instance":"work","name":"PRIVATE_FLAG","value":"example"});
        assert_eq!(rig.ask(&set)["reply"], "instance");
        rig.wait_until("the first secret check never started", |rig| {
            rig.account_calls("claude") > before
        });
        if removed {
            rig.keyring.remove("work", "PRIVATE_FLAG").unwrap();
        }
        read_claude_offer(&mut rig, Some("person@example.org"));
        let pending = rig.ask(&json!({"op":"status"}));
        std::fs::remove_file(wait).unwrap();
        assert_eq!(pending["harnesses"][0]["state"], "signed-in");
        let settled = rig.settled();
        assert_eq!(settled["signed_in_as"], "person@example.org");
        let expected = if removed { Value::Null } else { json!(["PRIVATE_FLAG"]) };
        assert_eq!(settled["sensitive_env_set"], expected);
        assert_claude_offer(&mut rig, 1);
    }
}

fn hold_model_reply(rig: &mut Rig, who: &str) -> HarnessEvent {
    let models = json!({"op":"models","instance":"work"});
    assert!(
        rig.svc
            .handle_request(8, true, false, &models, &mut rig.log)
            .reply
            .is_none()
    );
    rig.wait_until("the Model lookup never started", |rig| rig.handle.spawns() == 1);
    account_reply(Some(who))
}

#[test]
fn a_claude_initialization_without_an_account_still_checks_the_reported_version() {
    let mut rig = claude_account(None);
    assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
    std::fs::write(rig.dir.0.join("claude.no-version"), "").unwrap();
    std::fs::remove_file(rig.dir.0.join("claude.no-answer")).unwrap();
    std::fs::remove_file(rig.dir.0.join(".credentials.json")).unwrap();
    for (version, expected) in [("2.1.345", "sign-in-unknown"), ("2.1.284", "unsupported-version")] {
        let response = json!({"type":"control_response","response":{
            "request_id":"probe_init","subtype":"success","response":{"claude_code_version":version}
        }});
        std::fs::write(rig.dir.0.join("claude.response"), response.to_string()).unwrap();
        let checked = rig.check();
        assert_eq!(checked["version"], version);
        assert_eq!(checked["state"], expected);
        assert!(checked["signed_in_as"].is_null());
    }
}

#[test]
fn a_missing_claude_account_cannot_replace_a_confirmed_name_but_a_rejection_can() {
    let mut rig = claude_account(None);
    assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
    read_claude_offer(&mut rig, Some("person@example.org"));
    let silent = rig.dir.0.join("claude.no-answer");
    let refresh = json!({"op":"check-instances"});
    for (body, rejected) in [
        (json!({"account":null}), false),
        (json!({}), false),
        (json!({"account":{"tokenSource":"none"}}), true),
    ] {
        let response = json!({"type":"control_response","response":{
            "request_id":"probe_init","subtype":"success","response":body
        }});
        std::fs::write(rig.dir.0.join("claude.response"), response.to_string()).unwrap();
        std::fs::remove_file(&silent).unwrap();
        let checked = &rig.ask(&refresh)["instances"][0];
        std::fs::write(&silent, "").unwrap();
        let missed = &rig.ask(&refresh)["instances"][0];
        for result in [checked, missed] {
            if rejected {
                assert_eq!(result["state"], "not-signed-in");
                assert!(result["signed_in_as"].is_null());
            } else {
                assert_eq!(result["state"], "signed-in");
                assert_eq!(result["signed_in_as"], "person@example.org");
            }
        }
    }
}

#[test]
fn a_model_reply_before_the_account_request_cannot_override_the_later_rejection() {
    for before_version in [true, false] {
        let mut rig = claude_account(None);
        assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
        let held = before_version.then(|| hold_model_reply(&mut rig, "old@example.org"));
        let wait = rig.dir.0.join("claude.version-wait");
        std::fs::write(&wait, "").unwrap();
        std::fs::write(rig.dir.0.join("claude.signed-out"), "").unwrap();
        std::fs::remove_file(rig.dir.0.join("claude.no-answer")).unwrap();
        rig.request_check(7);
        rig.wait_until("the version check never started", |rig| {
            rig.dir.0.join("claude.version-waiting").exists()
        });
        let held = held.unwrap_or_else(|| hold_model_reply(&mut rig, "old@example.org"));
        answer_background_probe(&mut rig, held, 1);
        std::fs::remove_file(wait).unwrap();
        let checked = &rig.wait_for_reply(7)["instances"][0];
        assert_eq!(checked["state"], "not-signed-in");
        assert!(checked["signed_in_as"].is_null());
        std::fs::write(rig.dir.0.join("claude.no-answer"), "").unwrap();
        assert_eq!(rig.check()["state"], "not-signed-in");
    }
}

#[test]
fn a_delayed_model_reply_cannot_reverse_a_more_recent_account_request() {
    for (finished, rejected) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut rig = claude_account(None);
        assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
        let held = hold_model_reply(&mut rig, "person@example.org");
        let before = rig.account_calls("claude");
        let wait = rig.dir.0.join("claude.wait");
        std::fs::write(&wait, "").unwrap();
        if rejected {
            std::fs::write(rig.dir.0.join("claude.signed-out"), "").unwrap();
            std::fs::remove_file(rig.dir.0.join("claude.no-answer")).unwrap();
        }
        rig.request_check(7);
        rig.wait_until("the account check never started", |rig| {
            rig.account_calls("claude") > before
        });
        if finished {
            std::fs::remove_file(&wait).unwrap();
            let expected = if rejected { "not-signed-in" } else { "signed-in" };
            assert_eq!(rig.wait_for_reply(7)["instances"][0]["state"], expected);
        }
        answer_background_probe(&mut rig, held, 1);
        if !finished {
            std::fs::remove_file(wait).unwrap();
        }
        let checked = rig.settled();
        std::fs::write(rig.dir.0.join("claude.no-answer"), "").unwrap();
        let missed = &rig.ask(&json!({"op":"check-instances"}))["instances"][0];
        for result in [&checked, missed] {
            if rejected {
                assert_eq!(result["state"], "not-signed-in");
                assert!(result["signed_in_as"].is_null());
            } else {
                assert_eq!(result["state"], "signed-in");
                assert_eq!(result["signed_in_as"], "person@example.org");
            }
        }
    }
}

#[test]
fn confirming_the_same_account_again_does_not_repeat_the_instances_broadcast() {
    let mut rig = claude_account(Some("ANTHROPIC_API_KEY"));
    assert_eq!(rig.settled()["state"], "signed-in");
    rig.request_check(7);
    loop {
        readable(rig.svc.probe_fd().unwrap());
        let effects = rig.svc.on_probe_ready(&mut rig.log);
        assert!(
            effects
                .broadcasts
                .iter()
                .all(|event| event.message.get("instances").is_none())
        );
        if let Some(reply) = effects.replies.iter().find(|reply| reply.peer_id == 7) {
            assert_eq!(reply.message["instances"][0]["state"], "signed-in");
            break;
        }
    }
}

#[test]
fn a_live_answer_during_a_routine_check_outlasts_only_that_check() {
    for signed_in in [true, false] {
        let mut rig = claude_account(None);
        assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
        let before = rig.account_calls("claude");
        let wait = rig.dir.0.join("claude.wait");
        std::fs::write(&wait, "").unwrap();
        std::fs::remove_file(rig.dir.0.join("claude.no-answer")).unwrap();
        if signed_in {
            std::fs::write(rig.dir.0.join("claude.signed-out"), "").unwrap();
        }
        rig.request_check(6);
        rig.wait_until("the routine check never started", |rig| {
            rig.account_calls("claude") > before
        });
        read_claude_offer(&mut rig, signed_in.then_some("old@example.org"));
        std::fs::remove_file(wait).unwrap();
        let result = &rig.wait_for_reply(6)["instances"][0];
        if signed_in {
            assert_eq!(result["signed_in_as"], "old@example.org");
            assert_eq!(rig.check()["state"], "not-signed-in");
        } else {
            assert_eq!(result["state"], "not-signed-in");
            assert_eq!(rig.check()["state"], "signed-in");
        }
    }
}

#[test]
fn a_claude_check_queued_before_a_live_answer_can_reject_it_when_the_check_starts_later() {
    for signed_out in [true, false] {
        let mut rig = claude_account(None);
        assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
        let before = rig.account_calls("claude");
        let wait = rig.dir.0.join("claude.wait");
        std::fs::write(&wait, "").unwrap();
        rig.request_check(6);
        rig.wait_until("the older check never started", |rig| {
            rig.account_calls("claude") > before
        });
        let set = json!({"op":"set-instance-secret","instance":"work","name":"PRIVATE_FLAG","value":"example"});
        assert_eq!(rig.ask(&set)["reply"], "instance");
        read_claude_offer(&mut rig, Some("person@example.org"));
        rig.request_check(7);
        if signed_out {
            std::fs::remove_file(rig.dir.0.join("claude.no-answer")).unwrap();
            std::fs::write(rig.dir.0.join("claude.signed-out"), "").unwrap();
        }
        std::fs::remove_file(wait).unwrap();
        let result = &rig.wait_for_reply(7)["instances"][0];
        assert_eq!(result["sensitive_env_set"], json!(["PRIVATE_FLAG"]));
        if signed_out {
            assert_eq!(result["state"], "not-signed-in");
            assert!(result["signed_in_as"].is_null());
        } else {
            assert_eq!(result["state"], "signed-in");
            assert_eq!(result["signed_in_as"], "person@example.org");
        }
        assert_eq!(rig.account_calls("claude") - before, 2);
    }
}

#[test]
fn a_model_offer_survives_restart_while_changed_launch_keys_are_being_checked() {
    let mut rig = claude_account(Some("PRIVATE_FLAG"));
    assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
    let before = rig.account_calls("claude");
    let wait = rig.dir.0.join("claude.wait");
    std::fs::write(&wait, "").unwrap();
    rig.keyring.seed("work", "PRIVATE_FLAG", "example");
    read_claude_offer(&mut rig, Some("person@example.org"));
    rig.wait_until("the replacement check never started", |rig| {
        rig.account_calls("claude") > before
    });
    let mut rig = rig.restarted();
    std::fs::remove_file(wait).unwrap();
    rig.settled();
    assert_claude_offer(&mut rig, 0);
}

#[test]
fn a_model_probe_that_reads_an_externally_added_key_keeps_its_account_and_offer() {
    for earlier_check in [false, true] {
        let mut rig = claude_account(Some("PRIVATE_FLAG"));
        assert_eq!(rig.settled()["signed_in_as"], "old@example.org");
        let wait = rig.dir.0.join("claude.wait");
        if earlier_check {
            let before = rig.account_calls("claude");
            std::fs::write(&wait, "").unwrap();
            rig.request_check(9);
            rig.wait_until("the older check never started", |rig| {
                rig.account_calls("claude") > before
            });
        }
        rig.keyring.seed("work", "PRIVATE_FLAG", "example");
        read_claude_offer(&mut rig, Some("person@example.org"));
        if earlier_check {
            std::fs::remove_file(wait).unwrap();
        }
        assert_eq!(rig.settled()["signed_in_as"], "person@example.org");
        let checked = &rig.ask(&json!({"op":"check-instances"}))["instances"][0];
        assert_eq!(checked["signed_in_as"], "person@example.org");
        assert_eq!(checked["sensitive_env_set"], json!(["PRIVATE_FLAG"]));
        assert_claude_offer(&mut rig, 1);
        let mut rig = rig.restarted();
        rig.settled();
        assert_claude_offer(&mut rig, 0);
    }
}

#[test]
fn instance_requests_wait_for_the_replacement_check_after_a_send_reads_changed_keys() {
    let mut rig = codex_with_account(MemoryKeyring::unlocked(), true);
    assert_eq!(rig.settled()["state"], "signed-in");
    let before = rig.account_calls("codex");
    let wait = rig.dir.0.join("codex.wait");
    std::fs::write(&wait, "").unwrap();
    for (peer, op) in [(7, "check-instances"), (8, "instances")] {
        assert!(
            rig.svc
                .handle_request(peer, true, false, &json!({"op":op}), &mut rig.log)
                .reply
                .is_none()
        );
    }
    rig.wait_until("the older check never started", |rig| {
        rig.account_calls("codex") > before
    });
    rig.keyring.seed("work", "API_KEY", "example");
    let send = json!({"op":"send","instance":"work","text":"hello","mode":"read-only","cwd":common::home_dir()});
    assert_eq!(rig.ask(&send)["reply"], "sent");
    std::fs::remove_file(wait).unwrap();
    assert_codex_replies(&mut rig, json!(["API_KEY"]));
}

#[test]
fn a_send_that_reads_changed_keys_retires_only_the_older_sessions() {
    let mut rig = codex_with_account(MemoryKeyring::unlocked(), true);
    assert_eq!(rig.settled()["state"], "signed-in");
    let send = json!({"op":"send","instance":"work","text":"hello","mode":"read-only","cwd":common::home_dir()});
    let first = rig.ask(&send);
    let old = first["thread"].as_str().unwrap();
    drive_harness_start(&mut rig.svc, &mut rig.log, old);
    assert!(!rig.svc.thread_harness_stale(old));
    rig.keyring.seed("work", "API_KEY", "example");
    let second = rig.ask(&send);
    let new = second["thread"].as_str().unwrap();
    drive_harness_start(&mut rig.svc, &mut rig.log, new);
    assert!(rig.svc.thread_harness_stale(old));
    assert!(!rig.svc.thread_harness_stale(new));
    assert_eq!(rig.check()["sensitive_env_set"], json!(["API_KEY"]));
    assert!(!rig.svc.thread_harness_stale(new));
}

#[test]
fn a_missed_refresh_cannot_keep_a_local_only_sign_in_after_the_credentials_are_gone() {
    let mut rig = claude_account(Some("PRIVATE_FLAG"));
    let first = rig.settled();
    assert_eq!(first["state"], "signed-in");
    assert_eq!(first["signed_in_as"], "old@example.org");
    std::fs::remove_file(rig.dir.0.join(".credentials.json")).unwrap();
    let missed = rig.check();
    assert_eq!(missed["state"], "sign-in-unknown");
    assert!(missed["signed_in_as"].is_null());
    let blocked = rig.ask(&json!({"op":"send","instance":"work","text":"hello","cwd":rig.dir.0}));
    assert_eq!(blocked["code"], "refused");
    std::fs::write(rig.dir.0.join(".credentials.json"), r#"{"fixture":true}"#).unwrap();
    rig.svc.on_keyring_changed(&mut rig.log);
    assert_eq!(rig.settled()["state"], "sign-in-unknown");
    assert_eq!(rig.check()["state"], "signed-in");
}

#[test]
fn a_changed_launch_checks_sign_in_again_after_an_unanswered_check_with_an_unlocked_key() {
    let keyring = MemoryKeyring::unlocked();
    keyring.seed("work", "API_KEY", "example");
    let mut rig = codex_with_account(keyring, true);
    assert_eq!(rig.settled()["state"], "signed-in");
    let marker = rig.dir.0.join("codex.no-answer");
    std::fs::write(&marker, "").unwrap();
    let mut rig = rig.restarted();
    assert_eq!(rig.settled()["state"], "sign-in-unknown");
    let mut instance = rig.svc.settings_snapshot().instances[0].clone();
    instance.args.push("--example".into());
    let saved = rig.ask(&json!({"op":"update-instance","instance":instance}));
    assert_eq!(saved["instance"]["state"], "checking-sign-in", "{saved}");
    let settled = rig.settled();
    assert_eq!(settled["state"], "sign-in-unknown", "{settled}");
    assert!(settled["state_detail"].as_str().unwrap().contains("Check harnesses"));
    std::fs::remove_file(marker).unwrap();
    assert_eq!(rig.check()["state"], "signed-in");
}

fn unanswered_codex_session() -> (Rig, Store) {
    let rig = codex_with_account(MemoryKeyring::unlocked(), false);
    std::fs::write(rig.dir.0.join("codex.no-answer"), "").unwrap();
    let mut rig = rig.restarted();
    assert_eq!(rig.settled()["state"], "sign-in-unknown");
    let store = Store::open(&rig.dir.0.join("lever.db"), unix_now()).unwrap();
    let cwd = rig.dir.0.to_str().unwrap();
    store
        .create_discovered_thread("external", "Terminal", cwd, "work", "Work", "old", "read-only", 1, 1)
        .unwrap();
    (rig, store)
}

#[test]
fn an_unanswered_sign_in_check_allows_loading_history_for_resume_or_a_move() {
    for operation in ["set-model", "send", "resume"] {
        let (mut rig, store) = unanswered_codex_session();
        rig.add_main();
        assert_eq!(rig.settled()["state"], "sign-in-unknown");
        let cwd = rig.dir.0.to_str().unwrap();
        if operation == "set-model" {
            let query = json!({"op":"models","instance":"main","cwd":cwd});
            assert!(
                rig.svc
                    .handle_request(4, true, false, &query, &mut rig.log)
                    .reply
                    .is_none()
            );
            rig.handle.push_events([
                HarnessEvent::Initialized,
                HarnessEvent::ModelsProbed {
                    cwd: cwd.into(),
                    result: Ok(one_model_catalog("alpha")),
                },
            ]);
            assert_eq!(
                project_replies(&mut rig.svc, &mut rig.log, 1)[0].message["default"],
                "alpha"
            );
        }
        let page = |index| ImportedTurn {
            reference: Some(format!("page-{index}")),
            message: format!("Page {index}"),
            answer: format!("Notes {index}"),
            ..Default::default()
        };
        let mut history = SessionHistory {
            turns: vec![page(1)],
            ..Default::default()
        };
        store.import_thread_history("external", &history, None, 1).unwrap();
        assert!(store.update_discovered_thread("external", cwd, None, 2, true).unwrap());
        let request = match operation {
            "resume" => json!({"op":"resume","thread":"external"}),
            "set-model" => json!({"op":"set-model","thread":"external","instance":"main","model":"alpha"}),
            _ => json!({"op":"send","thread":"external","instance":"main","text":"hello","mode":"ask-first"}),
        };
        let pending = rig.svc.handle_request(3, true, false, &request, &mut rig.log);
        assert!(pending.reply.is_none(), "{operation}");
        drive_harness_start(&mut rig.svc, &mut rig.log, "external");
        rig.handle.push_event(HarnessEvent::Initialized);
        rig.svc.on_harness_readable(&mut rig.log);
        assert!(
            rig.handle.take_calls().contains(&RecordedCall::LoadSessionHistory {
                thread_id: "external".into(),
                session_id: "old".into(),
                cwd: cwd.into(),
            }),
            "{operation}"
        );
        history.turns.push(page(2));
        rig.handle.push_event(HarnessEvent::HistoryLoaded {
            thread_id: "external".into(),
            history,
            catalog: None,
        });
        let reply = &project_replies(&mut rig.svc, &mut rig.log, 1)[0].message;
        match operation {
            "set-model" => assert_eq!(reply["reply"], "model-set", "{}", reply["code"]),
            "send" => assert_eq!(reply["reply"], "sent", "{}", reply["code"]),
            _ => {
                assert_eq!(reply["reply"], "resumed");
                assert_eq!(reply["turns"][0]["answer"], "Notes 1");
                assert_eq!(reply["turns"][1]["answer"], "Notes 2");
            }
        }
    }
}

#[test]
fn an_unanswered_sign_in_check_keeps_the_session_available_for_deletion() {
    let (mut rig, _) = unanswered_codex_session();
    let delete = json!({"op":"delete","thread":"external"});
    let pending = rig.svc.handle_request(3, true, false, &delete, &mut rig.log);
    assert!(pending.reply.is_none(), "the harness must be asked to delete its copy");
    rig.handle.push_event(HarnessEvent::Initialized);
    rig.svc.on_harness_readable(&mut rig.log);
    assert!(rig.handle.take_calls().contains(&RecordedCall::DeleteSession {
        thread_id: "external".into(),
        session_id: "old".into(),
    }));
    rig.handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: "external".into(),
        result: Ok(()),
    });
    let effects = rig.svc.on_harness_readable(&mut rig.log);
    let reply = &effects.replies.iter().find(|r| r.peer_id == 3).unwrap().message;
    assert_eq!(reply["reply"], "deleted");
    assert!(reply["warning"].is_null());
}

#[test]
fn replacing_a_launch_secret_makes_an_unanswered_check_forget_the_old_sign_in() {
    let keyring = MemoryKeyring::unlocked();
    keyring.seed("work", "API_KEY", "example");
    let mut rig = codex_with_account(keyring, true);
    let initial = rig.settled();
    assert_eq!(initial["state"], "signed-in");
    assert_eq!(initial["signed_in_as"], "work@example.org");
    let marker = rig.dir.0.join("codex.no-answer");
    std::fs::write(&marker, "").unwrap();
    let saved = rig.ask(&json!({"op":"set-instance-secret","instance":"work","name":"API_KEY","value":"replacement"}));
    assert_eq!(saved["instance"]["state"], "checking-sign-in");
    assert!(saved["instance"]["signed_in_as"].is_null());
    let settled = rig.settled();
    assert_eq!(settled["state"], "sign-in-unknown");
    assert!(settled["signed_in_as"].is_null());
    let blocked = rig.ask(&json!({"op":"send","instance":"work","text":"hello","cwd":rig.dir.0}));
    assert_eq!(blocked["code"], "refused");
    std::fs::remove_file(marker).unwrap();
    let restored = rig.check();
    assert_eq!(restored["state"], "signed-in");
    assert_eq!(restored["signed_in_as"], "work@example.org");
}

#[test]
fn a_keyring_change_cannot_keep_an_old_sign_in_or_restore_it_from_a_session() {
    for observed in ["notification", "check", "unlock", "addition"] {
        let keyring = MemoryKeyring::unlocked();
        if observed != "addition" {
            keyring.seed("work", "API_KEY", "example");
        }
        let mut rig = codex_with_account(keyring, true);
        assert_eq!(rig.settled()["signed_in_as"], "work@example.org");
        let send = json!({"op":"send","instance":"work","text":"hello","mode":"read-only","cwd":rig.dir.0});
        let sent = rig.ask(&send);
        assert_eq!(sent["reply"], "sent", "{}", sent["code"]);
        let thread = sent["thread"].as_str().unwrap();
        drive_harness_start(&mut rig.svc, &mut rig.log, thread);
        let marker = rig.dir.0.join("codex.no-answer");
        std::fs::write(&marker, "").unwrap();
        rig.svc.on_keyring_changed(&mut rig.log);
        assert_eq!(rig.settled()["signed_in_as"], "work@example.org");
        if observed == "unlock" {
            rig.keyring.set_locked(true);
            rig.svc.on_keyring_changed(&mut rig.log);
            assert_eq!(rig.settled()["state"], "locked");
            rig.keyring.set_locked(false);
        }
        if observed == "addition" {
            rig.keyring.seed("work", "API_KEY", "example");
        } else {
            rig.keyring.remove("work", "API_KEY").unwrap();
        }
        if observed != "check" {
            rig.svc.on_keyring_changed(&mut rig.log);
            let changed = rig.settled();
            assert!(changed["signed_in_as"].is_null(), "{observed}");
            assert_eq!(changed["state"], "sign-in-unknown", "{observed}");
        }
        let missed = rig.check();
        assert_eq!(missed["state"], "sign-in-unknown", "{observed}");
        assert!(missed["signed_in_as"].is_null(), "{observed}");
        rig.handle.confirm_account("work@example.org");
        drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, thread, "old", "read-only");
        let after_session = rig.settled();
        assert_eq!(after_session["state"], "sign-in-unknown", "{observed}");
        assert!(after_session["signed_in_as"].is_null(), "{observed}");
        assert_eq!(rig.ask(&send)["code"], "refused", "{observed}");
        std::fs::remove_file(marker).unwrap();
        assert_eq!(rig.check()["signed_in_as"], "work@example.org");
    }
}

#[test]
fn rotating_a_secret_just_after_unlock_checks_the_account_once() {
    let keyring = MemoryKeyring::locked();
    keyring.seed("work", "API_KEY", "example");
    let mut rig = codex_with_account(keyring, true);
    assert_eq!(rig.settled()["state"], "locked");
    let before = rig.account_calls("codex");
    rig.keyring.set_locked(false);
    let rotate = json!({"op":"set-instance-secret","instance":"work","name":"API_KEY","value":"replacement"});
    let saved = rig.ask(&rotate);
    assert_eq!(saved["instance"]["state"], "checking-sign-in", "{saved}");
    assert_eq!(rig.settled()["state"], "signed-in");
    assert_eq!(rig.account_calls("codex") - before, 1);
}

#[test]
fn unlocking_an_account_not_yet_checked_asks_the_harness_before_reporting_a_sign_in() {
    let keyring = MemoryKeyring::locked();
    keyring.seed("work", "API_KEY", "example");
    let mut rig = codex_with_account(keyring, true);
    assert_eq!(rig.settled()["state"], "locked");
    let wait = rig.dir.0.join("codex.wait");
    std::fs::write(&wait, "").unwrap();
    rig.keyring.set_locked(false);
    rig.svc.on_keyring_changed(&mut rig.log);
    let choice = json!({"op":"delegate-targets","instance":"work"});
    rig.wait_until("the keyring stayed locked", |rig| {
        rig.ask(&choice)["targets"][0]["status"] != "locked"
    });
    let pending = rig.ask(&choice);
    std::fs::remove_file(wait).unwrap();
    assert_eq!(pending["targets"][0]["status"], "checking-sign-in", "{pending}");
    assert_eq!(rig.settled()["state"], "signed-in");
    assert_eq!(rig.ask(&choice)["targets"][0]["status"], "catalog-unknown");
}

#[test]
fn a_known_model_source_survives_the_first_account_check_after_restart() {
    let mut rig = codex_with_account(MemoryKeyring::unlocked(), false);
    assert_eq!(rig.settled()["state"], "signed-in");
    read_catalog(
        &mut rig.svc,
        &rig.handle,
        &mut rig.log,
        &common::home_dir(),
        "alpha",
        "high",
    );
    let status = json!({"op":"status"});
    assert_eq!(rig.ask(&status)["models_chosen"], true);
    let wait = rig.dir.0.join("codex.wait");
    std::fs::write(&wait, "").unwrap();
    let mut rig = rig.restarted();
    let pending = rig.ask(&status);
    std::fs::remove_file(wait).unwrap();
    assert_eq!(pending["harnesses"][0]["state"], "checking-sign-in");
    assert_eq!(pending["models_chosen"], true);
    assert_eq!(rig.settled()["state"], "signed-in");
}
